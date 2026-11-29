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
/* An image (a diagram's, with its src) is the canvas's to draw. */
#huntaway-a11y img { opacity: 0; }
/* A link over the text round it (a paragraph's spans have the paragraph's box): a press there is the link's. */
#huntaway-a11y a { z-index: 1; }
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
  doc.body.append(root)

  const canvas = () => doc.querySelector("body > canvas")
  const ime = () => doc.querySelector("body > textarea")
  const focusIme = () => ime()?.focus({ preventScroll: true })
  const recs = new Map() // path -> rec
  const scrollers = new Set() // the recs of scrolled boxes
  const byEl = new WeakMap() // element -> rec
  let frame = 0
  const pending = [] // requests GPUI was too busy to take
  // The field whose mirror the page focused (a script's focus(), Playwright's fill): it keeps the keyboard while its
  // field has GPUI's, though gpui_web takes it for its IME textarea as the field is focused. A press anywhere ends it.
  let owner = null
  let refocusing = false
  doc.addEventListener("pointerdown", () => (owner = null), true)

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
      scroller: !!n.sc,
      // The scroll last given it: a scroll of its own (a check's scrollIntoView) is GPUI's to make.
      st: 0,
      sl: 0,
      focused: false,
      asked: -1,
      x: 0,
      y: 0,
    }
    if (n.ty) el.type = n.ty
    if (n.t === "button") el.type = "button"
    if (r.field) {
      el.addEventListener("focus", () => {
        if (refocusing) return
        owner = r
        ask(r, "focus")
      })
      el.addEventListener("input", () => ask(r, "value", el.value, el.selectionStart ?? el.value.length, el.selectionEnd ?? el.value.length))
    }
    if (r.scroller) {
      scrollers.add(r)
      el.addEventListener("scroll", () => {
        if (scrolledBy(r)) settle()
      })
    }
    byEl.set(el, r)
    return r
  }

  // Whether the page scrolled a scrolled box's mirror (a check's scrollIntoView) since it was last given GPUI's
  // scroll: if so, GPUI's box is asked to scroll there.
  function scrolledBy(r) {
    const el = r.el
    if (!el.isConnected || (Math.abs(el.scrollTop - r.st) < 1 && Math.abs(el.scrollLeft - r.sl) < 1)) return false
    r.st = el.scrollTop
    r.sl = el.scrollLeft
    ask(r, "scroll", "", Math.max(0, Math.round(el.scrollLeft)), Math.max(0, Math.round(el.scrollTop)))
    return true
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
    // A scrolled box's children are placed in its scrolled content: from its corner less its scroll.
    r.gsl = r.scroller ? n.sc[0] : 0
    r.gst = r.scroller ? n.sc[1] : 0
    r.ox = n.x - r.gsl
    r.oy = n.y - r.gst
    // A node's `style` attribute is what the React element's inline style has that a check reads (a canvas's
    // `transform`): it comes after the box, on an element whose own children don't depend on it.
    const extra = (n.a ?? []).find(([k]) => k === "style")?.[1]
    const scroll = r.scroller ? ";overflow:auto;scrollbar-width:none;overflow-anchor:none" : ""
    // A run of text in its parent's (a paragraph's span) flows inline, unplaced, so the parent's innerText reads as
    // its text does.
    const box = n.il ? "position:static;display:inline" : `left:${n.x - parent.ox}px;top:${n.y - parent.oy}px;width:${n.w}px;height:${n.h}px`
    const css = `${box}${scroll}${extra ? `;${extra}` : ""}`
    if (css !== r.style) {
      r.el.setAttribute("style", css)
      r.style = css
    }
    const wanted = new Map()
    if (n.ro) wanted.set("role", n.ro)
    // An <img>'s name is its alt text.
    if (n.n != null) wanted.set(n.t === "img" ? "alt" : "aria-label", n.n)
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
    for (const [k, v] of n.a ?? []) if (k !== "style") wanted.set(k, v)
    for (const k of [...r.attrs.keys()]) if (!wanted.has(k)) setAttr(r, k, null)
    for (const [k, v] of wanted) setAttr(r, k, v)
    if (n.t === "input" && (n.ty === "checkbox" || n.ty === "radio")) r.el.checked = !!n.c
    if (r.field && n.v !== r.value) {
      r.value = n.v
      // A text area's text is its value too, as a React one's is (its default value, the text it was put in the page
      // with), which getByText reads: what's put in it while it doesn't have the keyboard, not what's typed there.
      if (n.t === "textarea" && !n.f && r.el.defaultValue !== (n.v ?? "")) {
        const focused = doc.activeElement === r.el
        const [start, end] = [r.el.selectionStart, r.el.selectionEnd]
        r.el.defaultValue = n.v ?? ""
        if (focused) r.el.setSelectionRange(start, end)
      }
      if (r.el.value !== n.v) {
        const focused = doc.activeElement === r.el
        r.el.value = n.v ?? ""
        if (focused) r.el.setSelectionRange(r.el.value.length, r.el.value.length)
      }
    }
    if (!r.field) {
      const text = n.s ?? null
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
    r.focused = !!n.f
    if (window.huntawayA11yDebug) setAttr(r, "data-gpui-focus", r.focused)
  }

  // Passages a node marks in its text (`data-highlight`: `name:start-end;…`) are the page's CSS highlights of those
  // names, as the React page marks them (a guide's passages asked about).
  let highlighted = new Set()
  function highlight(placed) {
    if (typeof Highlight === "undefined" || !CSS.highlights) return
    const byName = new Map()
    for (const r of placed) {
      const spec = r.attrs.get("data-highlight")
      if (!spec || !r.text) continue
      for (const part of spec.split(";")) {
        const m = /^(.+):(\d+)-(\d+)$/.exec(part)
        if (!m) continue
        const range = doc.createRange()
        const len = r.text.data.length
        range.setStart(r.text, Math.min(Number(m[2]), len))
        range.setEnd(r.text, Math.min(Number(m[3]), len))
        if (!byName.has(m[1])) byName.set(m[1], [])
        byName.get(m[1]).push(range)
      }
    }
    for (const name of highlighted) if (!byName.has(name)) CSS.highlights.delete(name)
    for (const [name, ranges] of byName) CSS.highlights.set(name, new Highlight(...ranges))
    highlighted = new Set(byName.keys())
  }

  function update(json) {
    // A scroll the page made goes to GPUI before the new frame's content is in (which may be shorter, and have the
    // browser clamp the box's scroll, which isn't the page's).
    const pageScrolled = new Set()
    for (const r of scrollers) if (scrolledBy(r)) pageScrolled.add(r)
    const tree = JSON.parse(json)
    frame = tree.frame
    const placed = []
    const seen = new Set()
    const cursor = new Map() // parent element -> the child last put in it
    const top = { el: root, x: 0, y: 0, ox: 0, oy: 0, text: null }
    for (const n of tree.nodes) {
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
    }
    for (const [path, r] of recs)
      if (!seen.has(path)) {
        r.el.remove()
        recs.delete(path)
        scrollers.delete(r)
      }
    // Scrolled as GPUI has them, now that their content is in; one the page scrolled since is GPUI's to follow.
    let again = pageScrolled.size > 0
    for (const r of placed)
      if (r.scroller) {
        if (pageScrolled.has(r)) continue
        if (Math.abs(r.el.scrollTop - r.gst) >= 1) r.el.scrollTop = r.gst
        if (Math.abs(r.el.scrollLeft - r.gsl) >= 1) r.el.scrollLeft = r.gsl
        // Where the browser put it (its content may end sooner than GPUI's): its scroll event is its own.
        r.st = r.el.scrollTop
        r.sl = r.el.scrollLeft
      }
    if (again) queueMicrotask(settle)
    highlight(placed)
    root.dataset.frame = String(frame)
    doc.body.dataset.a11y = String(frame)
    // The keyboard follows GPUI's focus: a field's mirror keeps it only while its field has GPUI's (once GPUI has
    // drawn since it was asked), and a focus lost with its element goes back to the IME textarea.
    if (owner && (!owner.el.isConnected || (!owner.focused && frame > owner.asked))) owner = null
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

  function tick() {
    // A scroll the page made (its scroll event may come after a check has acted on it) goes to GPUI first.
    let scrolled = false
    for (const r of scrollers) scrolled = scrolledBy(r) || scrolled
    while (pending.length) {
      if (!request(...pending[0])) break
      pending.shift()
    }
    if (scrolled) draw()
    const json = pull(frame)
    if (json) update(json)
    const c = canvas()
    if (c && root.style.cursor !== c.style.cursor) root.style.cursor = c.style.cursor
    requestAnimationFrame(tick)
  }
  requestAnimationFrame(tick)

  // All a pointer event was made with, to make it again at another point.
  const eventInit = (e) => ({
    bubbles: true,
    cancelable: true,
    composed: true,
    clientX: e.clientX,
    clientY: e.clientY,
    screenX: e.screenX,
    screenY: e.screenY,
    button: e.button,
    buttons: e.buttons,
    detail: e.detail,
    ctrlKey: e.ctrlKey,
    shiftKey: e.shiftKey,
    altKey: e.altKey,
    metaKey: e.metaKey,
    pointerId: e.pointerId,
    pointerType: e.pointerType,
    isPrimary: e.isPrimary,
    pressure: e.pressure,
    width: e.width,
    height: e.height,
  })
  // What a pointer event was made with, to make it again at another point.
  const pointerInit = (e) => ({
    bubbles: true,
    cancelable: true,
    composed: true,
    pointerId: e.pointerId || 1,
    pointerType: e.pointerType || "mouse",
    isPrimary: true,
    button: e.button,
    buttons: e.type === "pointerdown" ? ([1, 4, 2][e.button] ?? 1) : e.buttons,
    ctrlKey: e.ctrlKey,
    shiftKey: e.shiftKey,
    altKey: e.altKey,
    metaKey: e.metaKey,
  })
  // Events on the mirror go on to the canvas.
  // A scroll the page made since the last frame (a check scrolling an element into view, then pressing on it before
  // the next animation frame) is GPUI's before the press is, so the press lands where it was aimed.
  const syncScroll = () => {
    let scrolled = false
    for (const r of scrollers) scrolled = scrolledBy(r) || scrolled
    if (scrolled) settle()
  }
  // How far the element a press began on moved as GPUI's latest frame came in (the mirror shows the frame before
  // until its next animation frame, and a check aims at what it shows): the press and its moves and release go to
  // GPUI that much further, so they land on the element as they would in a React page's synchronously updated DOM.
  let aim = null
  const send = (e) => {
    const c = canvas()
    if (!c) return true
    const r = e.type === "pointerdown" ? recOf(e.target) : null
    const a = r?.el.getBoundingClientRect()
    if (e.type === "pointerdown" || e.type === "wheel" || e.type === "contextmenu") syncScroll()
    if (e.type === "pointerdown") {
      aim = null
      if (r) {
        settle()
        if (r.el.isConnected) {
          const b = r.el.getBoundingClientRect()
          if (Math.abs(b.left - a.left) >= 0.5 || Math.abs(b.top - a.top) >= 0.5) aim = { dx: b.left - a.left, dy: b.top - a.top }
        }
      }
    }
    const moved = aim && e.type.startsWith("pointer")
    const copy = moved ? new e.constructor(e.type, { ...eventInit(e), clientX: e.clientX + aim.dx, clientY: e.clientY + aim.dy }) : new e.constructor(e.type, e)
    if (e.type === "pointerup" || e.type === "pointercancel") aim = null
    return c.dispatchEvent(copy)
  }
  // The press's moves and release go to the canvas itself once it has captured the pointer: they're aimed the same.
  for (const type of ["pointermove", "pointerup", "pointercancel"])
    window.addEventListener(
      type,
      (e) => {
        const c = canvas()
        if (!aim || !e.isTrusted || !c || e.target !== c) return
        e.stopImmediatePropagation()
        const copy = new e.constructor(e.type, { ...eventInit(e), clientX: e.clientX + aim.dx, clientY: e.clientY + aim.dy })
        if (type !== "pointermove") aim = null
        c.dispatchEvent(copy)
      },
      true,
    )
  for (const type of ["pointerdown", "pointermove", "pointerup", "pointercancel"])
    root.addEventListener(type, (e) => {
      // A script's event with no point (`locator.dispatchEvent("pointerdown")`) lands at the element's centre.
      if (!e.isTrusted && e.clientX === 0 && e.clientY === 0) {
        const r = recOf(e.target)
        const c = canvas()
        if (!r || !c) return
        const box = r.el.getBoundingClientRect()
        const at = { clientX: box.left + box.width / 2, clientY: box.top + box.height / 2 }
        c.dispatchEvent(new e.constructor(e.type, { ...pointerInit(e), ...at }))
        return
      }
      send(e)
    })
  root.addEventListener("pointerover", (e) => {
    if (root.contains(e.relatedTarget)) return
    canvas()?.dispatchEvent(new PointerEvent("pointerenter", e))
  })
  root.addEventListener("mousedown", (e) => e.preventDefault())
  // Text the page selected in a node's own text (a check's Range, then a mouseup) is selected in GPUI's too.
  root.addEventListener("mouseup", () => {
    const sel = doc.getSelection()
    if (!sel || sel.isCollapsed || !sel.rangeCount) return
    const range = sel.getRangeAt(0)
    const r = recOf(range.startContainer)
    if (!r || range.startContainer !== r.text || range.endContainer !== r.text) return
    ask(r, "select", "", range.startOffset, range.endOffset)
    settle()
  })
  root.addEventListener("click", (e) => {
    const t = e.target
    const toggles = t instanceof HTMLInputElement && (t.type === "checkbox" || t.type === "radio")
    if (!toggles) e.preventDefault()
    // A click with no pointer (Enter or Space on a focused mirror button, a script's click()): GPUI gets one at the
    // element's centre.
    if (e.detail === 0) {
      const r = recOf(t)
      if (!r) return
      syncScroll()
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
  // A key sent to the page itself (a script's `dispatchEvent` on the window or the document, which a React page's
  // window listeners hear) goes to GPUI as one at the canvas does.
  for (const type of ["keydown", "keyup"])
    window.addEventListener(type, (e) => {
      if (e.target !== window && e.target !== doc && e.target !== doc.body) return
      const target = ime()
      if (target && !target.dispatchEvent(new KeyboardEvent(e.type, e))) e.preventDefault()
    })
}
