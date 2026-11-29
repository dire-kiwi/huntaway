//! The board's scripts in a document's frame, as source (they run in the frame, so they can't use anything from
//! outside): htmlFrame.ts' `noWebRtc`, `linksInNewTabs` and `keepPlace`, and planTheme.ts' `fitFrame`, `iaHtml`,
//! `iaDiagrams` and `iaForm`, as the React build's `String(fn)` gives them (their TypeScript types taken out). With
//! them, [`frame_doc`] and [`themed_plan`] make the same pages htmlFrame.ts' `frameDoc` and planTheme.ts' `themedPlan`
//! do, under the same policy (`FRAME_CSP`).

use huntaway_shared::frame_csp::FRAME_CSP;

/// planTheme.css, the plan theme: the React app's own file.
pub const PLAN_CSS: &str = include_str!("../../../../apps/web/src/components/task/planTheme.css");

pub(crate) const NO_WEB_RTC: &str = r##"function noWebRtc() {
  for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection"]) Reflect.deleteProperty(window, name)
  window.trustedTypes?.createPolicy("default", { createHTML: (s) => s, createScript: (s) => s, createScriptURL: (s) => s })
  const blobs = new Map()
  const createObjectURL = URL.createObjectURL.bind(URL)
  const revokeObjectURL = URL.revokeObjectURL.bind(URL)
  URL.createObjectURL = (obj) => {
    const url = createObjectURL(obj)
    if (obj instanceof Blob) blobs.set(url, obj)
    return url
  }
  URL.revokeObjectURL = (url) => {
    blobs.delete(url)
    revokeObjectURL(url)
  }
  const policy = 'self.trustedTypes?.createPolicy("default", { createHTML: (s) => s, createScript: (s) => s, createScriptURL: (s) => s });'
  const PageWorker = Worker
  window.Worker = class extends PageWorker {
    constructor(url, options) {
      const href = String(url)
      const blob = options?.type === "module" ? undefined : blobs.get(href)
      const own = blob ? createObjectURL(blob) : options?.type !== "module" && /^data:/i.test(href) ? href : null
      const script = `${policy}\nimportScripts(decodeURIComponent("${own === null ? "" : encodeURIComponent(own)}"));`
      super(own ? createObjectURL(new Blob([script], { type: "text/javascript" })) : url, options)
    }
  }
}"##;

pub(crate) const FIT_FRAME: &str = r##"function fitFrame() {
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
  const observe = (el) => [el, ...el.querySelectorAll("*")].forEach((e) => sizes.observe(e))
  addEventListener("DOMContentLoaded", () => {
    observe(document.body)
    new MutationObserver((changes) => {
      for (const c of changes) for (const n of c.addedNodes) if (n instanceof Element) observe(n)
      post()
    }).observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true })
    post()
  })
  for (const type of ["load", "transitionend", "animationend"]) addEventListener(type, post)
}"##;

pub(crate) const LINKS_IN_NEW_TABS: &str = r##"function linksInNewTabs() {
  const board = top
  const ask = (url) => {
    try {
      board?.postMessage({ iaOpen: new URL(url, document.baseURI).href }, "*")
    } catch {
      /* not a URL */
    }
  }
  addEventListener("click", (e) => {
    if (e.defaultPrevented) return
    const a = e.target instanceof Element ? e.target.closest("a[href], area[href]") : null
    const href = a?.getAttribute("href")?.trim() ?? ""
    if (!a || !href || href.startsWith("#") || /^javascript:/i.test(href)) return
    e.preventDefault()
    ask(href)
  })
  window.open = (url) => {
    if (url) ask(String(url))
    return null
  }
}"##;

const KEEP_PLACE: &str = r##"function keepPlace(y, inset) {
  const root = document.documentElement
  const pad = (b) => (root.style.paddingBottom = b ? `${b}px` : "")
  pad(inset)
  addEventListener("message", (e) => {
    if (e.source === parent && typeof e.data?.iaInset === "number") pad(e.data.iaInset)
  })
  let hold = false
  const stop = () => (hold = false)
  for (const type of ["wheel", "touchstart", "keydown", "pointerdown"]) addEventListener(type, stop, { capture: true, passive: true })
  addEventListener("load", () => {
    if (!y) return
    scrollTo(0, y)
    hold = true
    const until = performance.now() + 3000
    new ResizeObserver(() => hold && performance.now() < until && scrollTo(0, y)).observe(document.documentElement)
  })
  addEventListener("scroll", () => parent.postMessage({ iaScroll: scrollY }, "*"), { passive: true })
}"##;

const IA_HTML: &str = r##"function iaHtml(fit, popups) {
  const vars = ["--bg", "--panel", "--panel-2", "--raised", "--line", "--line-strong", "--fg", "--heading", "--muted", "--faint", "--accent", "--accent-bg"]
  vars.push("--ok", "--ok-bg", "--warn", "--warn-bg", "--danger", "--danger-bg", "--info", "--info-bg", "--font-sans", "--font-mono")
  const style = getComputedStyle(document.documentElement)
  const theme = vars.map((v) => `${v}:${style.getPropertyValue(v).trim()}`).join(";")
  const end = String.fromCharCode(60) + "/script>"
  const sizer = `<script>${fit}${end}`
  const head = `<!doctype html><meta charset="utf-8"><style>:root{color-scheme:dark;${theme}}html,body{margin:0;background:transparent}body{position:relative;display:flow-root;color:var(--fg);font:16px/1.6 var(--font-sans)}</style>${sizer}\n`
  addEventListener("message", (e) => {
    if (typeof e.data?.iaHtmlHeight !== "number") return
    for (const f of document.querySelectorAll("ia-html > iframe"))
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
}"##;

const IA_DIAGRAMS: &str = r##"function iaDiagrams() {
  const pending = new Map()
  addEventListener("message", (e) => {
    if (e.source !== parent || typeof e.data?.iaDiagram !== "string") return
    const entry = pending.get(e.data.iaDiagram)
    if (!entry) return
    const { host, pre, status } = entry
    if (typeof e.data.image === "string" && e.data.image.startsWith("data:image/svg+xml;")) {
      const img = document.createElement("img")
      img.alt = host.getAttribute("title") || "Diagram"
      img.src = e.data.image
      img.style.width = "100%"
      if (typeof e.data.width === "number" && e.data.width > 0) img.style.maxWidth = `${e.data.width}px`
      status.replaceWith(img)
    } else if (typeof e.data.error === "string") {
      status.className = "ia-diagram-error"
      status.setAttribute("role", "alert")
      status.textContent = `Mermaid: ${e.data.error}`
      pre.hidden = false
    } else return
    host.removeAttribute("aria-busy")
    pending.delete(e.data.iaDiagram)
  })
  const prefix = `${crypto.getRandomValues(new Uint32Array(4)).join("-")}-`
  for (const [i, pre] of [...document.querySelectorAll("ia-diagram > pre")].entries()) {
    const host = pre.parentElement
    if (!host) continue
    const id = prefix + i
    const status = document.createElement("p")
    status.textContent = "Drawing diagram…"
    status.setAttribute("role", "status")
    host.setAttribute("aria-busy", "true")
    pre.hidden = true
    host.append(status)
    pending.set(id, { host, pre, status })
    parent.postMessage({ iaDiagram: id, source: pre.textContent ?? "" }, "*")
  }
}"##;

const IA_FORM: &str = r##"function iaForm(saved, readOnly, key) {
  const OTHER = "\u0000other"
  const SPACES = /\s+/g
  const PICKED = ["selected", "checked"]
  const CHECKABLE = new Set(["radio", "checkbox"])
  const doc = document
  const clean = (s) => (s ?? "").replace(SPACES, " ").trim()
  let unnamed = 0
  for (const q of document.querySelectorAll("ia-question")) {
    const options = [...q.querySelectorAll(":scope > option")]
    const name = q.getAttribute("name") || `question-${++unnamed}`
    const asked = q.getAttribute("title") ?? q.getAttribute("label") ?? ""
    let type = (q.getAttribute("type") ?? "").toLowerCase()
    if (!["radio", "checkbox", "select", "text", "textarea", "number", "date"].includes(type)) type = options.length ? "radio" : "text"
    q.setAttribute("name", name)
    q.setAttribute("type", type)
    q.removeAttribute("title")
    q.setAttribute("data-question", asked)
    const body = document.createElement("div")
    body.className = "ia-answer"
    const selected = (o) => PICKED.some((a) => o.hasAttribute(a))
    const valueOf = (o) => o.getAttribute("value") ?? clean(o.textContent)
    if (type === "radio" || type === "checkbox") {
      const choice = (value, content, checked) => {
        const label = document.createElement("label")
        const input = document.createElement("input")
        input.type = type
        input.name = name
        input.value = value
        input.defaultChecked = checked
        const text = document.createElement("span")
        text.append(...content)
        label.append(input, text)
        body.append(label)
        return label
      }
      for (const o of options) {
        choice(valueOf(o), [...o.childNodes], selected(o))
        o.remove()
      }
      if (q.hasAttribute("other")) {
        const label = choice(OTHER, [document.createTextNode(q.getAttribute("other") || "Other")], false)
        const text = document.createElement("input")
        text.type = "text"
        text.className = "ia-other"
        text.dataset.iaOther = name
        text.placeholder = q.getAttribute("placeholder") ?? ""
        text.addEventListener("input", () => {
          const box = label.querySelector("input")
          if (box && text.value.trim()) box.checked = true
        })
        label.append(text)
      }
    } else if (type === "select") {
      const select = document.createElement("select")
      select.name = name
      if (!options.some(selected)) select.append(new Option(q.getAttribute("placeholder") ?? "Choose…", "", true, true))
      for (const o of options) {
        select.append(new Option(clean(o.textContent), valueOf(o), selected(o), selected(o)))
        o.remove()
      }
      body.append(select)
    } else {
      const input = document.createElement(type === "textarea" ? "textarea" : "input")
      input.name = name
      if (input instanceof HTMLInputElement) input.type = type
      else input.rows = Number(q.getAttribute("rows")) || 3
      input.placeholder = q.getAttribute("placeholder") ?? ""
      input.defaultValue = q.getAttribute("value") ?? ""
      body.append(input)
    }
    if (asked) {
      const head = document.createElement("div")
      head.className = "ia-ask"
      head.textContent = asked
      q.prepend(head)
    }
    q.append(body)
  }

  const SKIP = new Set(["submit", "button", "reset", "image", "file", "hidden", "password"])
  const checkable = (c) => c instanceof HTMLInputElement && CHECKABLE.has(c.type)
  const groups = () => {
    const all = new Map()
    for (const c of document.querySelectorAll("input[name], select[name], textarea[name]")) {
      if (c instanceof HTMLInputElement && SKIP.has(c.type)) continue
      const list = all.get(c.name) ?? []
      list.push(c)
      all.set(c.name, list)
    }
    return all
  }
  const otherBox = (name) => [...doc.querySelectorAll("input[data-ia-other]")].find((i) => i.dataset.iaOther === name)
  const question = (c) =>
    clean(
      c.closest("[data-question]")?.getAttribute("data-question") ||
        c.closest("fieldset")?.querySelector(":scope > legend")?.textContent ||
        c.getAttribute("aria-label") ||
        (checkable(c) ? null : c.labels?.[0]?.textContent) ||
        c.title,
    )
  const read = (name, controls) => {
    const v = []
    const answer = []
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
  const write = (name, controls, value) => {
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
  if (readOnly) for (const c of document.querySelectorAll("input, select, textarea")) c.disabled = true

  const report = (user, dropped = []) => {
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
  const changed = (e) => {
    const t = e.target
    if (!(t instanceof HTMLInputElement || t instanceof HTMLSelectElement || t instanceof HTMLTextAreaElement)) return
    const name = t.name || (t instanceof HTMLInputElement ? t.dataset.iaOther : "")
    if (!name) return
    touched.add(name)
    report(true)
  }
  document.addEventListener("input", changed)
  document.addEventListener("change", changed)
  document.addEventListener("submit", (e) => e.preventDefault())
  document.addEventListener("reset", (e) => {
    const form = e.target
    if (!(form instanceof HTMLFormElement)) return
    requestAnimationFrame(() => {
      if (e.defaultPrevented) return
      const names = new Set()
      for (const c of form.elements) {
        if (!(c instanceof HTMLInputElement || c instanceof HTMLSelectElement || c instanceof HTMLTextAreaElement)) continue
        const name = c.name || (c instanceof HTMLInputElement ? c.dataset.iaOther : "")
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
      for (const c of document.querySelectorAll("input, select, textarea")) {
        if (checkable(c)) c.checked = c.defaultChecked
        else if (c instanceof HTMLSelectElement) for (const o of c.options) o.selected = o.defaultSelected
        else c.value = c.defaultValue
      }
      report(false)
    }
  })
  report(false)
}"##;

/// `JSON.stringify(s)` with `<` escaped (planTheme.ts' `toJson(…).replace(/</g, "\\u003c")`): a string inside a
/// `<script>` that can't close it.
fn script_json(s: &str) -> String {
    serde_json::to_string(s)
        .unwrap_or_else(|_| "\"\"".into())
        .replace('<', "\\u003c")
}

/// A plan's content (not a whole page) as a page in the plan theme (`themedPlan`), with the components' scripts, read
/// only (HE-122: the board sends no answers): `board` for the board's own frame, where an `<ia-html>`'s links ask the
/// board; else a page of its own (a download), whose components may open popups.
pub fn themed_plan(html: &str, read_only: bool, board: bool) -> String {
    let fit = if board {
        format!("({NO_WEB_RTC})();({FIT_FRAME})();({LINKS_IN_NEW_TABS})()")
    } else {
        format!("({FIT_FRAME})()")
    };
    format!(
        "<!doctype html><meta charset=\"utf-8\"><style>{PLAN_CSS}</style>\n{html}\n<script>({IA_FORM})({{}}, {read_only}, null)</script>\n<script>({IA_HTML})({}, {})</script>\n<script>({IA_DIAGRAMS})()</script>",
        script_json(&fit),
        !board,
    )
}

/// A document's HTML in its frame (`frameDoc`): the policy and `noWebRtc` before anything of it, `keepPlace` (put back
/// at `y`, `inset` pixels left at its bottom) and `linksInNewTabs` after.
pub fn frame_doc(html: &str, y: f32, inset: f32) -> String {
    format!(
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"{FRAME_CSP}\"><script>({NO_WEB_RTC})()</script>\n{html}\n<script>({KEEP_PLACE})({},{});({LINKS_IN_NEW_TABS})()</script>",
        js_number(y),
        js_number(inset),
    )
}

/// A number as JavaScript writes it (`String(n)`): no `.0` on a whole one.
fn js_number(n: f32) -> String {
    if n.fract() == 0. {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_has_the_policy_first_and_keeps_its_place_last() {
        let doc = frame_doc("<h1>Plan</h1>", 120., 96.5);
        assert!(doc.starts_with(
            "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'"
        ));
        assert!(doc.contains("\n<h1>Plan</h1>\n"));
        assert!(doc.ends_with("})(120,96.5);(function linksInNewTabs() {\n  const board = top\n  const ask = (url) => {\n    try {\n      board?.postMessage({ iaOpen: new URL(url, document.baseURI).href }, \"*\")\n    } catch {\n      /* not a URL */\n    }\n  }\n  addEventListener(\"click\", (e) => {\n    if (e.defaultPrevented) return\n    const a = e.target instanceof Element ? e.target.closest(\"a[href], area[href]\") : null\n    const href = a?.getAttribute(\"href\")?.trim() ?? \"\"\n    if (!a || !href || href.startsWith(\"#\") || /^javascript:/i.test(href)) return\n    e.preventDefault()\n    ask(href)\n  })\n  window.open = (url) => {\n    if (url) ask(String(url))\n    return null\n  }\n})()</script>"));
    }

    #[test]
    fn a_themed_plan_has_the_theme_and_its_components() {
        let page = themed_plan("<h1>Dark mode</h1>", true, true);
        assert!(page.starts_with("<!doctype html><meta charset=\"utf-8\"><style>"));
        assert!(page.contains(
            "</style>\n<h1>Dark mode</h1>\n<script>(function iaForm(saved, readOnly, key)"
        ));
        assert!(page.contains("})({}, true, null)</script>"));
        // The sizer is a string in the script, which can't close it.
        assert!(!page.contains("(\"(function noWebRtc() {\\n  for (const name of [\\\"RTCPeerConnection\\\", \\\"webkitRTCPeerConnection\\\"]) Reflect.deleteProperty(window, name)\\n  window.trustedTypes?.createPolicy(\\\"default\\\", { createHTML: (s) => s, createScript: (s) => s, createScriptURL: (s) => s })\\n  const blobs = new Map()\\n</"));
        assert!(page.contains("}, false)</script>\n<script>(function iaDiagrams()"));
        assert!(themed_plan("x", true, false).contains("})(\"(function fitFrame() {"));
    }
}
