// The accessibility mirror's page side (HE-141, G0.3; docs/plan/rust/02-ui.md, Accessibility): a DOM copy of the
// nodes huntaway-a11y records as GPUI lays a frame out, over the canvas at the same boxes, transparent. rust/web's
// a11y.rs gives each frame's nodes as JSON (`pull`) and takes what the page asks of them (`request`).
//
// - Each node is an element of its role's tag (a <button>, an <input>, a <section>…) with its name, text, title,
//   placeholder, states and attributes, absolutely placed at the part of it that shows. Elements are kept from frame
//   to frame by their path (a node's key, or its tag and place among its siblings), so a focused field stays focused.
// - Pointer, wheel, context menu and drag events on the mirror are sent on to the canvas as copies at the same point,
//   so GPUI sees what a user did there; mousedown's default is cancelled, so the keyboard stays on gpui_web's IME
//   textarea and keys reach GPUI as they do over the bare canvas.
// - A text field's mirror is a real <input> or <textarea> holding the field's text. Focused from the page (a script's
//   focus(), Playwright's fill), it gives GPUI's field the keyboard; what is typed or put into it is sent to the field
//   as its new text and selection; keys that don't edit text (Enter, Escape, Tab, arrows up and down, shortcuts) go on
//   to GPUI. A click on it goes to the canvas like any other, so a user's typing and IME go through gpui_web's own.

const STYLE = `
#huntaway-a11y { position: fixed; left: 0; top: 0; width: 0; height: 0; overflow: visible; z-index: 0; pointer-events: none; }
#huntaway-a11y * { all: unset; position: absolute; display: block; box-sizing: border-box; pointer-events: auto;
  color: transparent; background: transparent; font: 1px/1px sans-serif; white-space: pre-wrap; overflow-wrap: anywhere;
  cursor: inherit; caret-color: transparent; outline: none; }
#huntaway-a11y input, #huntaway-a11y textarea { opacity: 0; resize: none; }
#huntaway-a11y [data-a11y-scroll] { overflow: hidden auto; scrollbar-width: none; }
#huntaway-a11y ::placeholder { color: transparent; }
#huntaway-a11y ::selection { background: transparent; }
/* gpui_web's IME textarea (1px at the corner), as nothing a check finds: a selector such as css=textarea is the mirror's
   field. It keeps the keyboard at no size. */
body > textarea { width: 0 !important; height: 0 !important; padding: 0 !important; border: 0 !important; }
`

// Keys a text field's mirror edits itself (its `input` event carries the change): the rest go to GPUI.
function editsText(e) {
  if (e.altKey) return false
  if (e.ctrlKey || e.metaKey) return /^[acvxyz]$/i.test(e.key)
  return e.key.length === 1 || ["Backspace", "Delete", "ArrowLeft", "ArrowRight", "Home", "End"].includes(e.key)
}

export function make_mirror(pull, request, draw) {
  const doc = document
  const style = doc.createElement("style")
  style.textContent = STYLE
  doc.head.append(style)
  const root = doc.createElement("div")
  root.id = "huntaway-a11y"
  // First in the page, so its fields come before gpui_web's IME textarea (a check's `querySelector("textarea")`).
  doc.body.prepend(root)

  const canvas = () => doc.querySelector("body > canvas")
  // gpui_web's IME textarea. While a field's mirror has the keyboard it's out of the page (kept, with where it was),
  // so the page has one text field where the React page has one (a check's `locator("textarea")`), and keys are
  // still dispatched to it (its listeners are its own).
  let imeEl = null
  let imeAt = null
  const ime = () => {
    if (!imeEl || (!imeEl.isConnected && !imeAt)) imeEl = doc.querySelector("body > textarea") ?? imeEl
    return imeEl
  }
  const detachIme = () => {
    const t = ime()
    if (!t?.isConnected) return
    imeAt = { parent: t.parentNode, next: t.nextSibling }
    t.remove()
  }
  const attachIme = () => {
    if (!imeEl || imeEl.isConnected || !imeAt) return
    const { parent, next } = imeAt
    parent.insertBefore(imeEl, next?.parentNode === parent ? next : null)
    imeAt = null
  }
  const focusIme = () => {
    attachIme()
    ime()?.focus({ preventScroll: true })
  }
  const recs = new Map() // path -> rec
  const byEl = new WeakMap() // element -> rec
  let frame = 0
  const pending = [] // requests GPUI was too busy to take
  // The field whose mirror the page focused (a script's focus(), Playwright's fill): it keeps the keyboard while its
  // field has GPUI's, though gpui_web takes it for its IME textarea as the field is focused. A press anywhere ends it.
  let owner = null
  let refocusing = false
  doc.addEventListener(
    "pointerdown",
    () => {
      owner = null
      // gpui_web gives a field it focuses its IME textarea, which must be in the page for that.
      attachIme()
    },
    true,
  )

  const recOf = (t) => {
    for (let el = t; el && el !== root; el = el.parentNode) {
      const r = byEl.get(el)
      if (r) return r
    }
    return null
  }
  const ask = (r, kind, text = "", start = 0, end = 0) => {
    r.asked = frame
    const done = request(r.path, kind, text, start, end)
    // `window.huntawayA11yDebug = true` logs what the mirror asks of GPUI.
    if (window.huntawayA11yDebug) console.log("a11y", kind, r.path, JSON.stringify(text), done)
    if (!done) pending.push([r.path, kind, text, start, end])
  }

  function make(n) {
    const el = doc.createElement(n.t)
    const r = {
      path: n.p,
      tag: n.t,
      type: n.ty,
      el,
      attrs: new Map(),
      style: "",
      text: null,
      value: undefined,
      field: n.fd,
      focused: false,
      asked: -1,
      x: 0,
      y: 0,
      // A scrolled box's (a node with `sc`): the scroll its children were placed at, the one last set or asked, and
      // the element that makes its content as tall as GPUI's.
      sy: 0,
      st: 0,
      spacer: null,
    }
    if (n.ty) el.type = n.ty
    // A file input given files (Playwright's setInputFiles): each goes to GPUI, its bytes as chars 0-255.
    if (n.ty === "file") {
      el.multiple = true
      el.addEventListener("change", async () => {
        for (const f of [...(el.files ?? [])]) {
          const bytes = new Uint8Array(await f.arrayBuffer())
          let data = ""
          for (let i = 0; i < bytes.length; i += 8192) data += String.fromCharCode(...bytes.subarray(i, i + 8192))
          ask(r, "file", `${f.name}\0${data}`)
        }
        el.value = ""
      })
    }
    if (n.t === "button") el.type = "button"
    if (r.field) {
      el.addEventListener("focus", () => {
        if (refocusing) return
        owner = r
        ask(r, "focus")
      })
      el.addEventListener("input", () => ask(r, "value", el.value, el.selectionStart ?? el.value.length, el.selectionEnd ?? el.value.length))
      // The caret moved in the mirror (an arrow, Home, a click in it): GPUI's moves with it.
      const moved = () => {
        if (doc.activeElement !== el || el.value !== r.value) return
        const [s0, s1] = [el.selectionStart ?? 0, el.selectionEnd ?? 0]
        if (r.sel && r.sel[0] === s0 && r.sel[1] === s1) return
        r.sel = [s0, s1]
        ask(r, "value", el.value, s0, s1)
      }
      el.addEventListener("keyup", moved)
      el.addEventListener("select", moved)
    }
    // A scrolled box scrolled from the page (a script's scrollTop, Playwright scrolling something into view): GPUI's
    // box is scrolled as far.
    el.addEventListener("scroll", () => {
      if (!r.spacer || Math.abs(el.scrollTop - r.st) < 0.5) return
      r.st = el.scrollTop
      ask(r, "scroll", String(el.scrollTop))
    })
    byEl.set(el, r)
    return r
  }

  function setAttr(r, name, value) {
    if (value === null || value === undefined || value === false) {
      if (r.attrs.has(name)) {
        r.el.removeAttribute(name)
        r.attrs.delete(name)
      }
      return
    }
    const v = value === true ? "" : String(value)
    if (r.attrs.get(name) !== v) {
      r.el.setAttribute(name, v)
      r.attrs.set(name, v)
    }
  }

  function apply(r, n, parent) {
    r.x = n.x
    r.y = n.y
    const css = `left:${n.x - parent.x}px;top:${n.y - parent.y + parent.sy}px;width:${n.w}px;height:${n.h}px`
    if (css !== r.style) {
      r.el.setAttribute("style", css)
      r.style = css
    }
    const wanted = new Map()
    if (n.ro) wanted.set("role", n.ro)
    if (n.n != null) wanted.set("aria-label", n.n)
    if (n.ti != null) wanted.set("title", n.ti)
    if (n.ph != null) wanted.set("placeholder", n.ph)
    const state = (attr, v) => v != null && wanted.set(attr, String(v))
    if (n.t !== "input") state("aria-checked", n.c)
    state("aria-selected", n.se)
    state("aria-expanded", n.ex)
    state("aria-pressed", n.pr)
    if (n.d)
      wanted.set(
        ["button", "input", "textarea"].includes(n.t) ? "disabled" : "aria-disabled",
        n.t === "button" || n.t === "input" || n.t === "textarea" ? true : "true",
      )
    if (n.t === "a") wanted.set("href", "#")
    for (const [k, v] of n.a ?? []) wanted.set(k, v)
    for (const k of [...r.attrs.keys()]) if (!wanted.has(k)) setAttr(r, k, null)
    for (const [k, v] of wanted) setAttr(r, k, v)
    if (n.t === "input" && (n.ty === "checkbox" || n.ty === "radio")) r.el.checked = !!n.c
    if (r.field && n.v !== r.value) {
      r.value = n.v
      if (r.el.value !== n.v) {
        const focused = doc.activeElement === r.el
        r.el.value = n.v ?? ""
        if (focused && !n.sl) r.el.setSelectionRange(r.el.value.length, r.el.value.length)
        r.gsel = null
      }
    }
    // GPUI's selection, where it changed (a key GPUI handled, a pick): the mirror's follows.
    if (r.field && n.sl && (!r.gsel || r.gsel[0] !== n.sl[0] || r.gsel[1] !== n.sl[1])) {
      r.gsel = n.sl
      r.sel = n.sl
      if (r.el.selectionStart !== n.sl[0] || r.el.selectionEnd !== n.sl[1]) r.el.setSelectionRange(n.sl[0], n.sl[1])
    }
    if (!r.field) setText(r, n.s ?? null)
    scroll(r, n)
    r.focused = !!n.f
    if (window.huntawayA11yDebug) setAttr(r, "data-gpui-focus", r.focused)
  }

  // A scrolled box: as tall inside as GPUI's content, scrolled as far as GPUI's (unless the page has asked for another
  // place GPUI hasn't drawn yet), its children placed in its content.
  function scroll(r, n) {
    if (!n.sc) {
      if (r.spacer) {
        r.spacer.remove()
        r.spacer = null
        r.el.removeAttribute("data-a11y-scroll")
      }
      r.sy = 0
      return
    }
    const [top, height] = n.sc
    if (!r.spacer) {
      r.spacer = doc.createElement("i")
      r.el.setAttribute("data-a11y-scroll", "")
      r.el.append(r.spacer)
    }
    const css = `left:0;top:0;width:1px;height:${Math.max(height, n.h)}px;pointer-events:none`
    if (r.spacer.getAttribute("style") !== css) r.spacer.setAttribute("style", css)
    if (frame > r.asked && Math.abs(r.el.scrollTop - top) >= 0.5) {
      r.el.scrollTop = top
      r.st = r.el.scrollTop
    }
    r.sy = top
  }

  function setText(r, text) {
    if (text === null) {
      if (r.text) {
        r.text.remove()
        r.text = null
      }
    } else if (!r.text) {
      r.text = doc.createTextNode(text)
      r.el.insertBefore(r.text, r.el.firstChild)
    } else if (r.text.data !== text) r.text.data = text
  }

  function update(json) {
    const tree = JSON.parse(json)
    frame = tree.frame
    const placed = []
    const seen = new Set()
    const cursor = new Map() // parent element -> the child last put in it
    const top = { el: root, x: 0, y: 0, sy: 0, text: null }
    // A table's cells (HE-141): what's in a <td> or <th> is its text, not elements of its own (but an icon's <svg>),
    // and a row's (or a head's) text is its cells', a tab between each, as innerText reads a table row.
    const cellOf = [] // node index -> the td/th it's in (-1: none)
    const rowOf = [] // node index -> the tr/thead it's in, or is (-1: none)
    const cellText = new Map() // td/th index -> its text
    const own = new Set() // the cells with text of their own
    for (const [i, n] of tree.nodes.entries()) {
      const u = n.u
      const parentTag = u >= 0 ? tree.nodes[u].t : null
      cellOf[i] = parentTag === "td" || parentTag === "th" ? u : u >= 0 ? cellOf[u] : -1
      rowOf[i] = n.t === "tr" || n.t === "thead" ? i : u >= 0 ? rowOf[u] : -1
      // A cell's own text (the view's, as React's innerText reads it) is its text; else what's in it, run together.
      if ((n.t === "td" || n.t === "th") && n.s != null) {
        cellText.set(i, n.s)
        own.add(i)
        n.s = undefined
      }
      if (cellOf[i] >= 0 && n.s && !own.has(cellOf[i])) cellText.set(cellOf[i], (cellText.get(cellOf[i]) ?? "") + n.s)
    }
    const rowCells = new Map() // tr/thead index -> its cells' indexes
    for (const [i, n] of tree.nodes.entries())
      if ((n.t === "td" || n.t === "th") && n.u >= 0 && rowOf[n.u] >= 0) {
        const row = rowOf[n.u]
        if (!rowCells.has(row)) rowCells.set(row, [])
        rowCells.get(row).push(i)
      }
    const rows = []
    for (const [i, n] of tree.nodes.entries()) {
      if (cellOf[i] >= 0 && n.t !== "svg") {
        // In a cell: its text is the cell's; anything in it (an icon) is placed from the cell.
        placed.push(n.u >= 0 ? placed[n.u] : top)
        continue
      }
      let path = n.p
      while (seen.has(path)) path += "'"
      n.p = path
      let r = recs.get(path)
      if (r && (r.tag !== n.t || r.type !== n.ty)) {
        r.el.remove()
        r = null
      }
      if (!r) {
        r = make(n)
        recs.set(path, r)
      }
      seen.add(path)
      const parent = n.u >= 0 ? placed[n.u] : top
      apply(r, n, parent)
      const prev = cursor.has(parent.el) ? cursor.get(parent.el) : parent.text
      const want = prev ? prev.nextSibling : parent.el.firstChild
      if (r.el.parentNode !== parent.el || r.el !== want) parent.el.insertBefore(r.el, want)
      cursor.set(parent.el, r.el)
      placed.push(r)
      if (rowCells.has(i))
        rows.push([
          r,
          rowCells
            .get(i)
            .map((c) => cellText.get(c) ?? "")
            .join("\t"),
        ])
    }
    for (const [r, text] of rows) setText(r, text)
    for (const [path, r] of recs)
      if (!seen.has(path)) {
        r.el.remove()
        recs.delete(path)
      }
    root.dataset.frame = String(frame)
    doc.body.dataset.a11y = String(frame)
    // The keyboard follows GPUI's focus: a field's mirror keeps it only while its field has GPUI's (once GPUI has
    // drawn since it was asked), and a focus lost with its element goes back to the IME textarea.
    if (owner && (!owner.el.isConnected || (!owner.focused && frame > owner.asked))) owner = null
    // A field GPUI gave the keyboard (a click on it, Tab, a dialog opening on it) has its mirror take it, as the
    // React page's field has the DOM's focus: typing goes in through the mirror (its `input` events).
    if (!owner) {
      const active = doc.activeElement
      const page = !active || active === doc.body || active === ime() || root.contains(active)
      const field = page && [...recs.values()].find((r) => r.field && r.focused)
      if (field) {
        owner = field
        field.asked = frame
      }
    }
    if (owner && owner.focused) detachIme()
    else attachIme()
    const a = doc.activeElement
    if (owner && owner.focused && a !== owner.el) {
      refocusing = true
      owner.el.focus({ preventScroll: true })
      refocusing = false
    } else if (!a || a === doc.body) focusIme()
    else if (root.contains(a)) {
      const r = recOf(a)
      if (!r || (r.field && !r.focused && frame > r.asked)) focusIme()
    }
  }

  // After an input GPUI may draw something else where the mirror still shows what was there (a menu closed, rows
  // moved), and a script's next step would find what was. Once the input has been handled (these listeners are on
  // the document and run after gpui_web's), GPUI draws the frame now rather than at the next animation frame, and the
  // mirror takes it in.
  const settle = () => {
    if (!draw()) return
    const json = pull(frame)
    if (json) update(json)
  }
  for (const type of ["pointerup", "keydown", "input", "wheel", "contextmenu"]) doc.addEventListener(type, settle)
  doc.addEventListener("scroll", settle, true)

  function tick() {
    while (pending.length) {
      if (!request(...pending[0])) break
      pending.shift()
    }
    const json = pull(frame)
    if (json) update(json)
    const c = canvas()
    if (c && root.style.cursor !== c.style.cursor) root.style.cursor = c.style.cursor
    requestAnimationFrame(tick)
  }
  requestAnimationFrame(tick)

  // Events on the mirror go on to the canvas.
  const send = (e) => {
    const c = canvas()
    if (!c) return true
    return c.dispatchEvent(new e.constructor(e.type, e))
  }
  for (const type of ["pointerdown", "pointermove", "pointerup", "pointercancel"])
    root.addEventListener(type, (e) => {
      send(e)
    })
  root.addEventListener("pointerover", (e) => {
    if (root.contains(e.relatedTarget)) return
    canvas()?.dispatchEvent(new PointerEvent("pointerenter", e))
  })
  root.addEventListener("mousedown", (e) => e.preventDefault())
  root.addEventListener("click", (e) => {
    const t = e.target
    const toggles = t instanceof HTMLInputElement && (t.type === "checkbox" || t.type === "radio")
    if (!toggles) e.preventDefault()
    // A click with no pointer (Enter or Space on a focused mirror button, a script's click()): GPUI gets one at the
    // element's centre.
    if (e.detail === 0) {
      const r = recOf(t)
      if (!r) return
      const box = r.el.getBoundingClientRect()
      const at = {
        clientX: box.left + box.width / 2,
        clientY: box.top + box.height / 2,
        bubbles: true,
        cancelable: true,
        pointerId: 1,
        pointerType: "mouse",
        isPrimary: true,
        button: 0,
      }
      canvas()?.dispatchEvent(new PointerEvent("pointerdown", { ...at, buttons: 1 }))
      canvas()?.dispatchEvent(new PointerEvent("pointerup", { ...at, buttons: 0 }))
    }
  })
  root.addEventListener("contextmenu", (e) => {
    e.preventDefault()
    send(e)
  })
  root.addEventListener(
    "wheel",
    (e) => {
      e.preventDefault()
      send(e)
    },
    { passive: false },
  )
  for (const type of ["dragenter", "dragover", "dragleave", "drop"])
    root.addEventListener(type, (e) => {
      if (type === "dragover" || type === "drop") e.preventDefault()
      send(e)
    })
  const keys = (e) => {
    const r = recOf(e.target)
    if (r?.field && e.type === "keydown" && editsText(e)) return
    // Enter and Space on a mirror button click it (above).
    if (!r?.field && e.target instanceof HTMLButtonElement && (e.key === "Enter" || e.key === " ")) return
    const target = ime()
    if (!target) return
    const handled = !target.dispatchEvent(new KeyboardEvent(e.type, e))
    if (handled || r?.field) e.preventDefault()
  }
  root.addEventListener("keydown", keys)
  root.addEventListener("keyup", keys)
}
