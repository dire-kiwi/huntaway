import type { Mermaid } from "mermaid"
import { errorText } from "../ui"

let loaded: Promise<Mermaid> | null = null
let renders = 0

const load = () =>
  (loaded ??= import("mermaid").then((m) => {
    m.default.initialize({ startOnLoad: false, theme: "dark", securityLevel: "strict", fontFamily: "Inter, ui-sans-serif, system-ui, sans-serif" })
    return m.default
  }))

export function renderMermaid(source: string): Promise<string> {
  return load().then((mermaid) => {
    const id = `ia-mermaid-${++renders}`
    return mermaid
      .render(id, source)
      .then((drawn) => asXml(drawn.svg))
      .finally(() => {
        document.getElementById(id)?.remove()
        document.getElementById(`d${id}`)?.remove()
      })
  })
}

export function asXml(svg: string): string {
  const root = new DOMParser().parseFromString(svg, "text/html").querySelector("svg")
  return root ? new XMLSerializer().serializeToString(root) : svg
}

export const diagramImage = (svg: string) => `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`
export const svgWidth = (svg: string) => Number(/viewBox="[-\d.]+[ ,]+[-\d.]+[ ,]+([\d.]+)/.exec(svg)?.[1]) || null

export function withPlanDiagrams(html: string): Promise<string> {
  const doc = new DOMParser().parseFromString(html, "text/html")
  const each = [...doc.querySelectorAll("ia-diagram > pre")].map((pre) => {
    const host = pre.parentElement
    if (!host) return Promise.resolve()
    return renderMermaid(pre.textContent ?? "").then(
      (svg) => {
        const img = Object.assign(doc.createElement("img"), { alt: host.getAttribute("title") || "Diagram", src: diagramImage(svg) })
        img.style.width = "100%"
        const width = svgWidth(svg)
        if (width) img.style.maxWidth = `${width}px`
        host.replaceChildren(img)
      },
      (e: unknown) => {
        const error = Object.assign(doc.createElement("div"), { className: "ia-diagram-error", textContent: `Mermaid: ${errorText(e)}` })
        pre.replaceWith(error)
        error.append(pre)
      },
    )
  })
  return Promise.all(each).then(() => `<!doctype html>\n${doc.documentElement.outerHTML}`)
}
