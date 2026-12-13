import { toJson } from "../ui/json"
import { linksInNewTabs, noWebRtc } from "./htmlFrame"

/** Reports an <ia-html> frame's body height to its parent frame on resize, DOM changes, load, and transitions. Runs as source. */
export function fitFrame() {
  let last = -1
  const post = () => {
    const body = document.body
    if (!body) return
    const height = Math.max(body.scrollHeight, Math.ceil(body.getBoundingClientRect().height))
    if (height === last) return
    last = height
    parent.postMessage({ iaHtmlHeight: height }, "*")
  }
  const sizes = new ResizeObserver(post)
  const observe = (el: Element) => [el, ...el.querySelectorAll("*")].forEach((e) => sizes.observe(e))
  addEventListener("DOMContentLoaded", () => {
    observe(document.body)
    new MutationObserver((changes) => {
      for (const c of changes) for (const n of c.addedNodes) if (n instanceof Element) observe(n)
      post()
    }).observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true })
    post()
  })
  for (const type of ["load", "transitionend", "animationend"]) addEventListener(type, post)
}

/** Turns each <ia-html>'s <template> into a sized sandboxed srcdoc iframe with the plan's theme variables. Runs as source. */
function iaHtml(fit: string, popups: boolean) {
  const style = getComputedStyle(document.documentElement)
  const theme =
    "bg panel panel-2 raised line line-strong fg heading muted faint accent accent-bg ok ok-bg warn warn-bg danger danger-bg info info-bg font-sans font-mono"
      .split(" ")
      .map((v) => `--${v}:${style.getPropertyValue(`--${v}`).trim()}`)
      .join(";")
  const sizer = `<script>${fit}${String.fromCharCode(60)}/script>`
  const head = `<!doctype html><meta charset="utf-8"><style>:root{color-scheme:dark;${theme}}html,body{margin:0;background:transparent}body{position:relative;display:flow-root;color:var(--fg);font:16px/1.6 var(--font-sans)}</style>${sizer}\n`
  addEventListener("message", (e) => {
    if (typeof e.data?.iaHtmlHeight !== "number") return
    for (const f of document.querySelectorAll<HTMLIFrameElement>("ia-html > iframe"))
      if (f.contentWindow === e.source) f.style.height = `${e.data.iaHtmlHeight}px`
  })
  const up = () => {
    for (const host of document.querySelectorAll("ia-html")) {
      const template = host.querySelector(":scope > template")
      if (!(template instanceof HTMLTemplateElement)) continue
      const frame = document.createElement("iframe")
      frame.sandbox.add("allow-scripts", "allow-forms")
      if (popups) frame.sandbox.add("allow-popups", "allow-popups-to-escape-sandbox")
      frame.title = host.getAttribute("title") ?? ""
      frame.srcdoc = head + template.innerHTML
      template.replaceWith(frame)
    }
  }
  if (document.readyState === "loading") addEventListener("DOMContentLoaded", up)
  else up()
}

type Control = HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement

/** Renders <ia-diagram><pre> Mermaid blocks via the parent frame and swaps in inert SVG data-URI images. Runs as source. */
function iaDiagrams() {
  const pending = new Map<string, { host: Element; pre: HTMLElement; status: HTMLElement }>()
  addEventListener("message", (e) => {
    if (e.source !== parent || typeof e.data?.iaDiagram !== "string") return
    const entry = pending.get(e.data.iaDiagram)
    if (!entry) return
    const { host, pre, status } = entry
    if (typeof e.data.image === "string" && e.data.image.startsWith("data:image/svg+xml;")) {
      const img = Object.assign(document.createElement("img"), { alt: host.getAttribute("title") || "Diagram", src: e.data.image })
      img.style.width = "100%"
      if (typeof e.data.width === "number" && e.data.width > 0) img.style.maxWidth = `${e.data.width}px`
      status.replaceWith(img)
    } else if (typeof e.data.error === "string") {
      Object.assign(status, { className: "ia-diagram-error", textContent: `Mermaid: ${e.data.error}` }).setAttribute("role", "alert")
      pre.hidden = false
    } else return
    host.removeAttribute("aria-busy")
    pending.delete(e.data.iaDiagram)
  })
  const prefix = `${crypto.getRandomValues(new Uint32Array(4)).join("-")}-`
  for (const [i, pre] of [...document.querySelectorAll<HTMLElement>("ia-diagram > pre")].entries()) {
    const host = pre.parentElement
    if (!host) continue
    const id = prefix + i
    const status = Object.assign(document.createElement("p"), { textContent: "Drawing diagram…" })
    status.setAttribute("role", "status")
    host.setAttribute("aria-busy", "true")
    pre.hidden = true
    host.append(status)
    pending.set(id, { host, pre, status })
    parent.postMessage({ iaDiagram: id, source: pre.textContent ?? "" }, "*")
  }
}

/** Turns <ia-question> elements into form fields and reports all named fields to the parent frame (iaForm). Runs as source. */
function iaForm(saved: Record<string, { readonly v: ReadonlyArray<string>; readonly o?: string | undefined }>, readOnly: boolean, key: string | null) {
  const doc = document
  const OTHER = "\u0000other"
  const SPACES = /\s+/g
  const PICKED = ["selected", "checked"]
  const CHECKABLE = new Set(["radio", "checkbox"])
  const SKIP = new Set(["submit", "button", "reset", "image", "file", "hidden", "password"])
  const OTHER_KEY = "iaOther"
  const clean = (s: string | null | undefined) => (s ?? "").replace(SPACES, " ").trim()
  const el = <K extends "div" | "label" | "input" | "span" | "select" | "textarea">(
    tag: K,
    props: Partial<HTMLElementTagNameMap[K]> = {},
    ...children: (Node | string)[]
  ): HTMLElementTagNameMap[K] => {
    const node = Object.assign(doc.createElement(tag), props)
    node.append(...children)
    return node
  }
  const checkable = (c: Control): c is HTMLInputElement => c instanceof HTMLInputElement && CHECKABLE.has(c.type)
  const fieldName = (n: unknown) =>
    n instanceof HTMLInputElement ? n.name || n.dataset[OTHER_KEY] || "" : n instanceof HTMLSelectElement || n instanceof HTMLTextAreaElement ? n.name : ""

  let unnamed = 0
  for (const q of doc.querySelectorAll("ia-question")) {
    const options = [...q.querySelectorAll(":scope > option")]
    const name = q.getAttribute("name") || `question-${++unnamed}`
    const asked = q.getAttribute("title") ?? q.getAttribute("label") ?? ""
    let type = (q.getAttribute("type") ?? "").toLowerCase()
    if (!["radio", "checkbox", "select", "text", "textarea", "number", "date"].includes(type)) type = options.length ? "radio" : "text"
    q.setAttribute("name", name)
    q.setAttribute("type", type)
    q.removeAttribute("title")
    q.setAttribute("data-question", asked)
    const body = el("div", { className: "ia-answer" })
    const selected = (o: Element) => PICKED.some((a) => o.hasAttribute(a))
    const valueOf = (o: Element) => o.getAttribute("value") ?? clean(o.textContent)
    if (CHECKABLE.has(type)) {
      const choice = (value: string, content: (Node | string)[], checked: boolean) => {
        const label = el("label", {}, el("input", { type, name, value, defaultChecked: checked }), el("span", {}, ...content))
        body.append(label)
        return label
      }
      for (const o of options) {
        choice(valueOf(o), [...o.childNodes], selected(o))
        o.remove()
      }
      if (q.hasAttribute("other")) {
        const label = choice(OTHER, [q.getAttribute("other") || "Other"], false)
        const text = el("input", { type: "text", className: "ia-other", placeholder: q.getAttribute("placeholder") ?? "" })
        text.dataset[OTHER_KEY] = name
        text.addEventListener("input", () => {
          const box = label.querySelector("input")
          if (box && text.value.trim()) box.checked = true
        })
        label.append(text)
      }
    } else if (type === "select") {
      const select = el("select", { name })
      if (!options.some(selected)) select.append(new Option(q.getAttribute("placeholder") ?? "Choose…", "", true, true))
      for (const o of options) {
        select.append(new Option(clean(o.textContent), valueOf(o), selected(o), selected(o)))
        o.remove()
      }
      body.append(select)
    } else {
      const common = { name, placeholder: q.getAttribute("placeholder") ?? "", defaultValue: q.getAttribute("value") ?? "" }
      body.append(type === "textarea" ? el("textarea", { ...common, rows: Number(q.getAttribute("rows")) || 3 }) : el("input", { ...common, type }))
    }
    if (asked) q.prepend(el("div", { className: "ia-ask" }, asked))
    q.append(body)
  }

  const groups = () => {
    const all = new Map<string, Control[]>()
    for (const c of doc.querySelectorAll<Control>("input[name], select[name], textarea[name]")) {
      if (c instanceof HTMLInputElement && SKIP.has(c.type)) continue
      const list = all.get(c.name) ?? []
      list.push(c)
      all.set(c.name, list)
    }
    return all
  }
  const otherBox = (name: string) => [...doc.querySelectorAll<HTMLInputElement>("input[data-ia-other]")].find((i) => i.dataset[OTHER_KEY] === name)
  const question = (c: Control) =>
    clean(
      c.closest("[data-question]")?.getAttribute("data-question") ||
        c.closest("fieldset")?.querySelector(":scope > legend")?.textContent ||
        c.getAttribute("aria-label") ||
        (checkable(c) ? null : c.labels?.[0]?.textContent) ||
        c.title,
    )
  const read = (name: string, controls: Control[]) => {
    const v: string[] = []
    const answer: string[] = []
    const other = otherBox(name)?.value ?? ""
    for (const c of controls) {
      if (checkable(c)) {
        if (!c.checked) continue
        v.push(c.value)
        const label = clean(c.labels?.[0]?.textContent) || c.value
        answer.push(c.value === OTHER ? (other.trim() ? `${label}: ${other.trim()}` : label) : label)
      } else if (c instanceof HTMLSelectElement) {
        for (const o of c.selectedOptions) {
          if (!o.value) continue
          v.push(o.value)
          answer.push(clean(o.text) || o.value)
        }
      } else {
        v.push(c.value)
        if (c.value.trim()) answer.push(c.value.trim())
      }
    }
    return { value: other ? { v, o: other } : { v }, answer }
  }
  const write = (name: string, controls: Control[], value: { readonly v: ReadonlyArray<string>; readonly o?: string | undefined }) => {
    let i = 0
    for (const c of controls) {
      if (checkable(c)) c.checked = value.v.includes(c.value)
      else if (c instanceof HTMLSelectElement) for (const o of c.options) o.selected = value.v.includes(o.value)
      else c.value = value.v[i++] ?? ""
    }
    const other = otherBox(name)
    if (other) other.value = value.o ?? ""
  }

  const initial = new Map([...groups()].map(([name, controls]) => [name, read(name, controls)]))
  const touched = new Set(Object.keys(saved))
  for (const [name, controls] of groups()) if (saved[name]) write(name, controls, saved[name])
  if (readOnly) for (const c of doc.querySelectorAll<Control>("input, select, textarea")) c.disabled = true

  const report = (user: boolean, dropped: string[] = []) => {
    const fields = [...groups()].flatMap(([name, controls]) => {
      const first = controls[0]
      if (!first) return []
      const now = read(name, controls)
      return [
        { name, label: question(first), type: first.type, value: now.value, answer: now.answer, touched: touched.has(name), initial: initial.get(name) ?? now },
      ]
    })
    parent.postMessage({ iaForm: fields, iaFormUser: user, iaFormKey: key, iaFormDropped: dropped }, "*")
  }
  const changed = (e: Event) => {
    const name = fieldName(e.target)
    if (!name) return
    touched.add(name)
    report(true)
  }
  doc.addEventListener("input", changed)
  doc.addEventListener("change", changed)
  doc.addEventListener("submit", (e) => e.preventDefault())
  doc.addEventListener("reset", (e) => {
    const form = e.target
    if (!(form instanceof HTMLFormElement)) return
    requestAnimationFrame(() => {
      if (e.defaultPrevented) return
      const names = new Set<string>()
      for (const c of form.elements) {
        const name = fieldName(c)
        if (name) names.add(name)
      }
      if (!names.size) return
      for (const name of names) touched.delete(name)
      report(true, [...names])
    })
  })
  addEventListener("message", (e) => {
    if (e.source !== parent) return
    if (Array.isArray(e.data?.iaFormSent)) for (const name of e.data.iaFormSent) touched.delete(name)
    if (e.data?.iaFormReset) {
      touched.clear()
      for (const c of doc.querySelectorAll<Control>("input, select, textarea")) {
        if (checkable(c)) c.checked = c.defaultChecked
        else if (c instanceof HTMLSelectElement) for (const o of c.options) o.selected = o.defaultSelected
        else c.value = c.defaultValue
      }
      report(false)
    }
  })
  report(false)
}

/** Whether a plan is already a whole HTML page (shown as-is rather than wrapped in the plan theme). */
export const isWholePage = (html: string) => /^\s*(<!--[\s\S]*?-->\s*)*<(!doctype|html)\b/i.test(html)

const esc = (v: unknown) => toJson(v).replace(/</g, "\\u003c")

/** Wraps a plan's HTML fragment in the plan theme stylesheet and component scripts. */
export function themedPlan(
  html: string,
  css: string,
  form: {
    answers?: Record<string, { readonly v: ReadonlyArray<string>; readonly o?: string | undefined }>
    readOnly?: boolean
    key?: string | undefined
    board?: boolean
  } = {},
): string {
  const fit = form.board ? `(${String(noWebRtc)})();(${String(fitFrame)})();(${String(linksInNewTabs)})()` : `(${String(fitFrame)})()`
  return (
    `<!doctype html><meta charset="utf-8"><style>${css}</style>\n${html}\n` +
    `<script>(${String(iaForm)})(${esc(form.answers ?? {})}, ${String(!!form.readOnly)}, ${esc(form.key ?? null)})</script>\n` +
    `<script>(${String(iaHtml)})(${toJson(fit)}, ${String(!form.board)})</script>\n<script>(${String(iaDiagrams)})()</script>`
  )
}
