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
#huntaway-a11y { position: fixed; left: 0; top: 0; width: 100vw; height: 100vh; overflow: hidden; z-index: 0; pointer-events: none; }
#huntaway-a11y * { all: unset; position: absolute; display: block; box-sizing: border-box; pointer-events: auto;
  color: transparent; background: transparent; font: 1px/1px sans-serif; white-space: pre-wrap; overflow-wrap: anywhere;
  cursor: inherit; caret-color: transparent; outline: none; -webkit-text-fill-color: transparent; }
#huntaway-a11y input, #huntaway-a11y textarea { opacity: 0; resize: none; }
/* Where Tab got to, on an element GPUI draws no focus on. */
#huntaway-a11y [data-tabbed] { outline: 2px solid #7c7cff; outline-offset: -1px; border-radius: 6px; }
/* A scroller's element scrolls its content (its descendants, placed in it), as big as GPUI's. */
#huntaway-a11y [data-a11y-scroll] { scrollbar-width: none; overflow-anchor: none; }
/* An image (a diagram's, with its src) is the canvas's to draw. */
#huntaway-a11y img { opacity: 0; }
/* A link over the text round it (a paragraph's spans have the paragraph's box): a press there is the link's. */
#huntaway-a11y a { z-index: 1; }
/* And a button drawn over a link (a file's Remove) over it. */
#huntaway-a11y a + button { z-index: 1; }
#huntaway-a11y [data-a11y-scroll]::after { content: ""; position: absolute; left: 0; top: 0; width: var(--sw); height: var(--sh);
  pointer-events: none; }
#huntaway-a11y ::placeholder { color: transparent; }
#huntaway-a11y ::selection { background: transparent; }
/* The nodes GPUI draws over a frame (a toolbar on an agent's page, data-over-frames), over the frames' layer. */
#huntaway-a11y-over { position: fixed; left: 0; top: 0; width: 0; height: 0; overflow: visible; z-index: 2; pointer-events: none; }
#huntaway-a11y-over * { all: unset; position: absolute; display: block; box-sizing: border-box; pointer-events: auto;
  color: transparent; background: transparent; font: 1px/1px sans-serif; white-space: pre-wrap; overflow-wrap: anywhere;
  cursor: inherit; caret-color: transparent; outline: none; }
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

// The DOM's own `scrollTop`, which a scrolled box's mirror wraps (see `scroll`).
const TOP = Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop")
// A scroller the browser scrolled back as far as it can go because its content got shorter: that isn't the page's
// scrolling (`at` is where it was, GPUI's or the page's).
const clamped = (el, at) => {
  const now = TOP.get.call(el)
  return now < at - 1 && now >= el.scrollHeight - el.clientHeight - 1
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
  // A node GPUI draws over a frame (`data-over-frames`), with what's in it, is in a layer over the frames' (rust/web's
  // frames.rs), so a check's click there finds it rather than the frame; its events go to the canvas as the rest do.
  const over = doc.createElement("div")
  over.id = "huntaway-a11y-over"
  doc.body.append(over)

  const canvas = () => doc.querySelector("body > canvas")
  // gpui_web's IME textarea. It's out of the page (kept, with where it was) unless a GPUI field has the keyboard
  // without its mirror having it, so the page has the text fields the React page has (a check's `locator("textarea")`);
  // keys are still dispatched to it (its listeners are its own), from the mirror's fields and from the page's body.
  let imeEl = null
  let imeAt = null
  const ime = () => {
    if (!imeEl || (!imeEl.isConnected && !imeAt)) imeEl = doc.querySelector("body > textarea") ?? imeEl
    return imeEl
  }
  const isIme = (el) => !!el && el === imeEl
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
  // What the last press was on (null after a key), and the field GPUI's focus was on in the last frame.
  let pressed = null
  let gpuiField = null
  doc.addEventListener("pointerdown", (e) => (pressed = e.target), true)
  doc.addEventListener("keydown", () => (pressed = null), true)
  // Tab, where GPUI doesn't take it (a dialog's goes round it), moves through the mirror as through any page, in the
  // order it's drawn. An element that has a focus of GPUI's (a card: `tabindex="0"`) gets it, so GPUI draws its ring and
  // hears its keys; on one that hasn't, GPUI's focus is nowhere, so it doesn't take the page's back, and the mirror shows
  // where the keyboard is.
  let tabbing = false
  let tabbed = null
  const focusable = (r) => r?.attrs.get("tabindex") === "0"
  doc.addEventListener("keydown", (e) => (tabbing = e.key === "Tab"), true)
  doc.addEventListener("keydown", (e) => e.defaultPrevented && (tabbing = false))
  doc.addEventListener("keyup", () => (tabbing = false), true)
  doc.addEventListener("focusin", (e) => {
    tabbed?.removeAttribute("data-tabbed")
    tabbed = null
    const r = tabbing && recOf(e.target)
    tabbing = false
    if (!r || r.field) return
    owner = null
    if (!focusable(r)) {
      tabbed = r.el
      tabbed.setAttribute("data-tabbed", "")
    }
    ask(r, focusable(r) ? "focus" : "blur")
    settle()
  })
  // gpui_web takes the keyboard back for its IME textarea in a timeout after GPUI's focus moves, which can land between
  // a script's focus() and its typing (Playwright's fill: focus, select, insert): what it typed went to GPUI's field at
  // its caret, in front of the text it was replacing. The owner's mirror takes it straight back, as the next frame's
  // update would.
  doc.addEventListener(
    "focusin",
    (e) => {
      if (refocusing || !owner || !owner.el.isConnected || e.target !== ime()) return
      refocusing = true
      owner.el.focus({ preventScroll: true })
      refocusing = false
    },
    true,
  )

  const recOf = (t) => {
    for (let el = t; el && el !== root && el !== over; el = el.parentNode) {
      const r = byEl.get(el)
      if (r) return r
    }
    return null
  }
  // What it asked was taken once GPUI's frame `at` was laid out (`request`'s answer; -1 while GPUI is busy): only a
  // later frame shows it. That can be past the last frame the mirror read (GPUI draws after the mirror's tick in the
  // same animation frame), and that frame, read next, would otherwise count as the one after: a field's focus asked
  // just then was given back to the IME textarea, and a fill's text went to the field GPUI's focus was still on.
  const taken = (r, at) => {
    r.asked = Math.max(frame, at)
  }
  // This frame was drawn with all that was typed in the field's mirror: it has the field's answer, which can be the
  // text it had before (a number kept within its limits, a letter it doesn't take), and the mirror shows that. An
  // earlier frame doesn't have what was typed since, which stays.
  const answered = (r) => r.typed && frame > r.asked && !pending.some(([p]) => p === r)
  const ask = (r, kind, text = "", start = 0, end = 0) => {
    r.asked = frame
    const at = request(r.path, kind, text, start, end)
    // `window.huntawayA11yDebug = true` logs what the mirror asks of GPUI.
    if (window.huntawayA11yDebug) console.log("a11y", kind, r.path, JSON.stringify(text), start, end, at)
    // Not taken yet: the frames GPUI draws meanwhile don't count against it (a field's focus asked during an event
    // GPUI was still handling would be given back to the IME textarea before GPUI had it).
    if (at < 0) {
      r.asked = Infinity
      pending.push([r, [r.path, kind, text, start, end]])
    } else taken(r, at)
  }

  // A run of text marked `data-a11y-inline` (a paragraph's text between its links) is a bare text node in its
  // parent, as the React paragraph's text is: the paragraph is what a text match finds, with all its text.
  const inline = (n) => n.a?.some(([k]) => k === "data-a11y-inline")

  function make(n) {
    const el = inline(n) ? doc.createTextNode("") : doc.createElement(n.t)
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
      // Typed in since the last frame that answered it (`answered`).
      typed: false,
      x: 0,
      y: 0,
      // A scrolled box's (a node with `sc`): the scroll its children were placed at, the one last set or asked, and
      // the element that makes its content as tall as GPUI's.
      sy: 0,
      st: 0,
      placed: false,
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
    // A colour input: its click opens the browser's picker (see "click" below), and each colour picked goes to GPUI.
    if (n.ty === "color") el.addEventListener("input", () => ask(r, "value", el.value))
    if (n.t === "button") el.type = "button"
    if (r.field) {
      el.addEventListener("focus", () => {
        if (refocusing) return
        owner = r
        ask(r, "focus")
      })
      // An input method's composition (Japanese, Chinese…) in the mirror is GPUI's marked text: its events go on to
      // gpui_web's IME textarea, whose handlers mark it in the field and commit it at its end, as they do when the
      // textarea has the keyboard. Meanwhile the mirror's text is the browser's (written, it would end the
      // composition) and its `input`s aren't the field's new text.
      for (const type of ["compositionstart", "compositionupdate", "compositionend"])
        el.addEventListener(type, (e) => {
          r.composing = type !== "compositionend"
          r.typed = false
          ime()?.dispatchEvent(new CompositionEvent(type, { data: e.data, bubbles: true, cancelable: true }))
          if (type === "compositionend") {
            r.sel = [el.selectionStart ?? 0, el.selectionEnd ?? 0]
            settle()
          }
        })
      el.addEventListener("input", (e) => {
        if (r.composing || e.isComposing) return
        r.typed = true
        ask(r, "value", el.value, el.selectionStart ?? el.value.length, el.selectionEnd ?? el.value.length)
      })
      // The caret moved in the mirror (an arrow, Home, a click in it): GPUI's moves with it.
      const moved = () => {
        if (r.composing || doc.activeElement !== el || el.value !== r.value) return
        const [s0, s1] = [el.selectionStart ?? 0, el.selectionEnd ?? 0]
        if (r.sel && r.sel[0] === s0 && r.sel[1] === s1) return
        r.sel = [s0, s1]
        ask(r, "value", el.value, s0, s1)
      }
      el.addEventListener("keyup", moved)
      el.addEventListener("select", moved)
    }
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
    // In a scroller, a node is placed in its content: where it is plus how far the scroller is scrolled. A node's
    // "style" attribute is what its element shows of its own (a pen label's colour), after its place. One that doesn't
    // show takes no pointer events.
    const [sx, sy] = parent.scroll ?? [0, 0]
    r.scroll = n.sc ?? null
    r.w = n.w
    r.h = n.h
    r.hid = !!n.hid
    if (r.el.nodeType === Node.TEXT_NODE) {
      if (r.el.data !== (n.s ?? "")) r.el.data = n.s ?? ""
      return
    }
    // What it's drawn inside (its scroller), where it doesn't show: a press on it, or a scroll to it, wheels there.
    r.mask = n.hid && n.m && n.m[2] >= 24 && n.m[3] >= 24 && n.w > 0 && n.h > 0 ? { x: n.m[0], y: n.m[1], w: n.m[2], h: n.m[3] } : null
    // One scrolled out of a scroller the mirror doesn't have takes a press (which scrolls it in, below) under everything
    // that shows, so it can't stand over what does; one that doesn't show for another reason takes none.
    const hidden = n.hid ? (r.mask ? ";z-index:-1" : ";pointer-events:none") : ""
    const own = (n.a ?? []).find(([k]) => k === "style")?.[1]
    // A run of text in its parent's (a paragraph's span) flows inline, unplaced, so the parent's innerText reads as
    // its text does.
    const box = n.il ? "position:static;display:inline" : `left:${n.x - parent.x + sx}px;top:${n.y - parent.y + sy}px;width:${n.w}px;height:${n.h}px`
    let css = `${box}${own ? `;${own}` : ""}${hidden}`
    // Its content is at least as big as where GPUI has it scrolled to, and its box: a list's height (the sum of its
    // rows as last measured) can be short of the scroll it shows while a row it has drawn taller isn't summed yet, and
    // the page's box, clamped to the shorter content, would show its rows that much lower than GPUI draws them (a
    // press there would miss them).
    if (r.scroll) {
      const [sx0, sy0, sw, sh] = r.scroll
      css += `;overflow:auto;--sw:${Math.max(sw, sx0 + n.w)}px;--sh:${Math.max(sh, sy0 + n.h)}px`
    }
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
    r.order = (n.a ?? []).some(([k]) => k === "data-a11y-order")
    if (n.t === "a") wanted.set("href", "#")
    if (r.scroll) wanted.set("data-a11y-scroll", true)
    for (const [k, v] of n.a ?? []) if (k !== "style") wanted.set(k, v)
    for (const k of [...r.attrs.keys()]) if (!wanted.has(k)) setAttr(r, k, null)
    for (const [k, v] of wanted) setAttr(r, k, v)
    if (n.t === "input" && (n.ty === "checkbox" || n.ty === "radio")) r.el.checked = !!n.c
    if (n.ty === "color" && n.v !== r.value) {
      r.value = n.v
      if (r.el.value !== n.v) r.el.value = n.v
    }
    // React renders a text area with the text it mounts with as its content (its default value), which a check's
    // getByText finds: the mirror's does too, as it's made.
    // Its caret at the end, as a value set (below) leaves it, which is where a focus() puts the field's typing.
    if (r.field && r.tag === "textarea" && r.value === undefined) {
      r.el.textContent = n.v ?? ""
      r.el.setSelectionRange(r.el.value.length, r.el.value.length)
    }
    if (r.field && r.composing) {
      // An input method's text is the browser's in the mirror until the composition ends (see `make`).
      r.value = n.v
    } else if (r.field && (n.v !== r.value || answered(r))) {
      r.value = n.v
      if (answered(r)) r.typed = false
      // A text area's text is its value too, as a React one's is (its default value, the text it was put in the page
      // with), which getByText reads: what's put in it while it doesn't have the keyboard, not what's typed there.
      if (n.t === "textarea" && !n.f && r.el.defaultValue !== (n.v ?? "")) {
        const focused = doc.activeElement === r.el
        const [start, end] = [r.el.selectionStart, r.el.selectionEnd]
        r.el.defaultValue = n.v ?? ""
        // (Its caret where setting its value would leave it: at the end, else where it was.)
        if (focused) r.el.setSelectionRange(start, end)
        else r.el.setSelectionRange(r.el.value.length, r.el.value.length)
      }
      if (r.el.value !== n.v) {
        const focused = doc.activeElement === r.el
        r.el.value = n.v ?? ""
        if (focused && !n.sl && r.el.selectionStart !== null) r.el.setSelectionRange(r.el.value.length, r.el.value.length)
        r.gsel = null
      }
    }
    // GPUI's selection, where it changed (a key GPUI handled, a pick): the mirror's follows.
    if (r.field && !r.composing && n.sl && (!r.gsel || r.gsel[0] !== n.sl[0] || r.gsel[1] !== n.sl[1])) {
      r.gsel = n.sl
      r.sel = n.sl
      // (A number field has no selection to set: `selectionStart` is null.)
      if (r.el.selectionStart !== null && (r.el.selectionStart !== n.sl[0] || r.el.selectionEnd !== n.sl[1])) r.el.setSelectionRange(n.sl[0], n.sl[1])
    }
    if (!r.field) setText(r, n.s ?? null)
    if (r.scroll) syncScrollTop(r)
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

  // A script's `scrollTop = …` on a scroller is GPUI's scroll at once: asked and drawn before the script's next line
  // reads where things are, as the React page's DOM has it (the scroll event comes a frame later).
  function syncScrollTop(r) {
    if (r.syncTop) return
    r.syncTop = true
    Object.defineProperty(r.el, "scrollTop", {
      configurable: true,
      get: () => TOP.get.call(r.el),
      set: (v) => {
        TOP.set.call(r.el, v)
        const [x, y] = [r.el.scrollLeft, TOP.get.call(r.el)]
        if (!r.scroll || (Math.abs(y - r.scroll[1]) <= 1 && !r.synced) || (r.synced && Math.abs(y - r.synced[1]) <= 1)) return
        r.target = null
        r.synced = [x, y]
        ask(r, "scroll", "", Math.max(0, Math.round(x)), Math.max(0, Math.round(y)))
        settle()
      },
    })
  }

  // A node with `data-frame-slot` (a page shown full screen, in its dialog) holds that frame: its box from the frames'
  // layer (rust/web's frames.rs, which goes on placing it in page pixels) is moved into the node's element, in a box at
  // the page's corner, so a check finds the frame inside the dialog. It goes back to the layer with the node.
  function slot(r) {
    const id = r.attrs.get("data-frame-slot")
    if (id === undefined) return unslot(r)
    if (!r.slot) {
      r.slot = doc.createElement("div")
      r.el.append(r.slot)
    }
    const css = `left:${-r.x}px;top:${-r.y}px;width:0;height:0;overflow:visible;pointer-events:none`
    if (r.slot.getAttribute("style") !== css) r.slot.setAttribute("style", css)
    const clip = doc.querySelector(`[data-frame-id="${CSS.escape(id)}"]`)
    if (clip && clip.parentNode !== r.slot) {
      r.slotHome = clip.parentNode
      r.slot.append(clip)
    }
  }
  function unslot(r) {
    if (!r.slot) return
    for (const clip of [...r.slot.children]) r.slotHome?.append(clip)
    r.slot.remove()
    r.slot = null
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
    const sorted = new Set() // parents whose children are put in the order they're shown
    const cursor = new Map() // parent element -> the child last put in it
    const top = { el: root, x: 0, y: 0, text: null, scroll: null }
    const overTop = { el: over, x: 0, y: 0, text: null, scroll: null }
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
      const parent = n.a?.some(([k]) => k === "data-over-frames") ? overTop : n.u >= 0 ? placed[n.u] : top
      apply(r, n, parent)
      const prev = cursor.has(parent.el) ? cursor.get(parent.el) : parent.text
      const want = prev ? prev.nextSibling : parent.el.firstChild
      if (parent.order) {
        // Its children go in the order they're shown, top to bottom (sorted below), not the order they're recorded.
        if (r.el.parentNode !== parent.el) parent.el.append(r.el)
        sorted.add(parent)
      } else if (r.el.parentNode !== parent.el || r.el !== want) {
        parent.el.insertBefore(r.el, want)
      }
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
    for (const p of sorted) {
      const kids = [...p.el.children].map((el) => byEl.get(el)).filter(Boolean)
      const order = kids.toSorted((a, b) => a.y - b.y)
      if (order.some((r, i) => r !== kids[i])) for (const r of order) p.el.append(r.el)
    }
    for (const [r, text] of rows) setText(r, text)
    for (const [path, r] of recs)
      if (!seen.has(path)) {
        unslot(r)
        r.el.remove()
        recs.delete(path)
      }
    for (const r of placed) slot(r)
    // Scrollers to where GPUI has them, once their content is in: smoothly where the node says so (and it was there
    // before), else at once. While that's under way, the scrolling it makes isn't the page's.
    for (const r of placed) {
      if (!r.scroll) continue
      const [x, y, , , smooth] = r.scroll
      if (r.synced && Math.abs(r.synced[0] - x) <= 1 && Math.abs(r.synced[1] - y) <= 1) continue
      const first = !r.synced
      r.synced = [x, y]
      if (Math.abs(r.el.scrollLeft - x) <= 1 && Math.abs(r.el.scrollTop - y) <= 1) {
        r.target = null
        continue
      }
      r.target = [x, y]
      const glide = smooth && !first
      r.el.scrollTo({ left: x, top: y, behavior: glide ? "smooth" : "instant" })
      // An instant scroll is there already: a script's scroll before its event comes is the page's own.
      if (!glide) r.target = null
    }
    highlight(placed)
    root.dataset.frame = String(frame)
    doc.body.dataset.a11y = String(frame)
    // The keyboard follows GPUI's focus: a field's mirror keeps it only while its field has GPUI's (once GPUI has
    // drawn since it was asked), and a focus lost with its element goes back to the IME textarea.
    if (owner && (!owner.el.isConnected || (!owner.focused && frame > owner.asked))) owner = null
    // A field GPUI gave the keyboard (a click on it, Tab, a dialog opening on it) has its mirror take it, as the
    // React page's field has the DOM's focus: typing goes in through the mirror (its `input` events).
    if (!owner) {
      const active = doc.activeElement
      const page = !active || active === doc.body || isIme(active) || root.contains(active)
      const field = page && [...recs.values()].find((r) => r.field && r.focused)
      if (field) {
        owner = field
        field.asked = frame
      }
    }
    // The IME textarea is in the page only for a GPUI field whose mirror doesn't have the keyboard.
    const fieldFocused = [...recs.values()].some((r) => r.field && r.focused)
    if (owner?.focused || !fieldFocused) detachIme()
    else attachIme()
    gpuiField = [...recs.values()].find((r) => r.field && r.focused && r.el.isConnected) ?? null
    // An element that keeps the keyboard itself (a menu's item) has the page's focus while it has GPUI's, unless a
    // field does; keys on it go on to GPUI (`keys` below).
    const held = !owner && !pending.length && placed.findLast((r) => r.focused && !r.field)
    if (held && doc.activeElement !== held.el) {
      const a = doc.activeElement
      if (!a || a === doc.body || a === ime() || (root.contains(a) && !recOf(a)?.field)) {
        // Focusable by a script only, unless it's in the Tab order already (a select's button): it stays there.
        if (!held.el.hasAttribute("tabindex") && held.el.tabIndex < 0) held.el.setAttribute("tabindex", "-1")
        held.el.focus({ preventScroll: true })
      }
    }
    const a = doc.activeElement
    // A frame took the keyboard (a page in it focused itself, or was clicked): it keeps it, as on the React page.
    if (a instanceof HTMLIFrameElement) owner = null
    else if (owner && owner.focused && a !== owner.el) {
      refocusing = true
      owner.el.focus({ preventScroll: true })
      refocusing = false
    } else if ((!a || a === doc.body) && fieldFocused) focusIme()
    else if (root.contains(a) || over.contains(a)) {
      const r = recOf(a)
      if (!r || (r.field && !r.focused && frame > r.asked)) {
        if (fieldFocused) focusIme()
        else a.blur()
      }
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
  // The pointer coming over the mirror (a script's click moves there before it presses) has GPUI's latest frame in the
  // mirror first, once a frame at most: a check's click tests what's at its point when it presses (Playwright's hit
  // target check, which runs before the mirror's listeners), and has to find there what GPUI draws there, as on the
  // React page. A card that moved since the mirror last took a frame (its run ended, and it went to a column under
  // the side panel) is then a press Playwright holds back and tries again, rather than one on what's drawn over it now.
  let ticks = 0
  let movedAt = -1
  doc.addEventListener(
    "pointermove",
    (e) => {
      if (!e.isTrusted || e.buttons || movedAt === ticks || !(root.contains(e.target) || over.contains(e.target))) return
      movedAt = ticks
      settle()
    },
    true,
  )

  // A scroller scrolled from the page (a script's scrollTo or scrollTop, scrollIntoView): GPUI scrolls it there. Its
  // own syncing to GPUI isn't, until it has got where it was going (or ended elsewhere: a swipe took over).
  const scrolled = (e, ended) => {
    const r = byEl.get(e.target)
    if (!r?.scroll) return
    const [x, y] = [r.el.scrollLeft, r.el.scrollTop]
    if (r.target) {
      const there = Math.abs(x - r.target[0]) <= 1 && Math.abs(y - r.target[1]) <= 1
      if (!there && !ended) return
      r.target = null
      if (there) return
    }
    if (Math.abs(x - r.scroll[0]) <= 1 && Math.abs(y - r.scroll[1]) <= 1) return
    if (clamped(r.el, (r.synced ?? r.scroll)[1])) return
    r.synced = [x, y]
    ask(r, "scroll", "", Math.max(0, Math.round(x)), Math.max(0, Math.round(y)))
    settle()
  }
  root.addEventListener("scroll", (e) => scrolled(e, false), true)
  root.addEventListener("scrollend", (e) => scrolled(e, true), true)

  // A context menu closes as the page scrolls, as the React one does (ui/ContextMenu.tsx): not for its own scrolling,
  // nor for a scroller marked `data-autoscroll` (a thread following its agent) unless what the menu is on is in it.
  // Escape goes to GPUI, whose menu has the keyboard.
  let anchor = null
  // What was right-pressed, before GPUI opens the menu over it (the contextmenu event that follows is the menu's).
  doc.addEventListener(
    "pointerdown",
    (e) => {
      if (e.button === 2 && e.target instanceof Node && root.contains(e.target)) anchor = e.target
    },
    true,
  )
  doc.addEventListener(
    "scroll",
    (e) => {
      const t = e.target
      if (!(t instanceof Element) || !root.contains(t)) return
      const menu = root.querySelector("[role=menu]")
      if (!menu || menu.contains(t)) return
      if (t.hasAttribute("data-autoscroll") && !(anchor && t.contains(anchor))) return
      const target = ime()
      if (!target) return
      for (const type of ["keydown", "keyup"]) target.dispatchEvent(new KeyboardEvent(type, { key: "Escape", code: "Escape", bubbles: true, cancelable: true }))
      settle()
    },
    true,
  )

  function tick() {
    ticks++
    while (pending.length) {
      const [r, args] = pending[0]
      const at = request(...args)
      if (at < 0) break
      taken(r, at)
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
  // A scroller the page scrolled whose scroll event hasn't come yet (Playwright scrolls an element into view and
  // clicks it before the next frame): GPUI is told first, so the press lands where the page shows it.
  const flushScrolls = () => {
    let moved = false
    for (const r of recs.values()) {
      if (!r.scroll || r.target || !r.el.isConnected) continue
      const [x, y] = [r.el.scrollLeft, r.el.scrollTop]
      if (Math.abs(x - r.scroll[0]) <= 1 && Math.abs(y - r.scroll[1]) <= 1) continue
      if (r.synced && Math.abs(x - r.synced[0]) <= 1 && Math.abs(y - r.synced[1]) <= 1) continue
      if (clamped(r.el, (r.synced ?? r.scroll)[1])) continue
      r.synced = [x, y]
      ask(r, "scroll", "", Math.max(0, Math.round(x)), Math.max(0, Math.round(y)))
      moved = true
    }
    if (moved) settle()
  }
  // A press goes to where its element is now: GPUI may have laid the page out again since the mirror last took a frame
  // (a pill that came in front of the tabs), and a script's click aimed at the element's box as the mirror showed it.
  // The frame is drawn and taken as the press starts, and the press (to its release) moves as the element did.
  let shift = null
  // The element a press is on, and where it was, while the press lasts.
  let pressed_at = null
  // How far what `find` finds moved from `before`, for event `e` to follow it: null where it's gone, or where it went
  // isn't what's at the point it would be pressed at now (a card that went to a column under the side panel, whose
  // press there would be the panel's). A press that can't follow lands where it was aimed, on what's there now, as a
  // user's would.
  const follow = (e, find, before) => {
    const el = find()
    const after = el?.getBoundingClientRect()
    if (!after) return null
    const d = [after.left - before.left, after.top - before.top]
    if (!d[0] && !d[1]) return d
    const hit = doc.elementFromPoint(e.clientX + d[0], e.clientY + d[1])
    return hit && el.contains(hit) ? d : null
  }
  const send = (e) => {
    const c = canvas()
    if (!c) return true
    if (e.type === "pointerdown" || e.type === "contextmenu") flushScrolls()
    if (e.type === "pointerdown") {
      const r = recOf(e.target)
      // A card that moved to another column is another element there: it's followed by its task.
      const card = r?.el.closest?.("[data-task]")
      const task = card?.getAttribute("data-task")
      const before = (card ?? r?.el)?.getBoundingClientRect()
      // A control that moved to another parent (the task header's tabs going to a row of their own as the frame that
      // opened the task is measured) is another element there: it's followed by what it's called, where one element
      // is called that (the end of its path, a named node's role and name).
      const tail = r?.path.slice(r.path.lastIndexOf("/") + 1)
      const moved = () => {
        if (!tail?.includes(":")) return null
        const found = [...recs.values()].filter((x) => x.el.isConnected && x.path.endsWith(`/${tail}`))
        return found.length === 1 ? found[0].el : null
      }
      const find = () => (card?.isConnected ? card : task ? root.querySelector(`[data-task="${CSS.escape(task)}"]`) : r?.el.isConnected ? r.el : moved())
      settle()
      shift = before ? follow(e, find, before) : null
      pressed_at = before ? { find, before } : null
    } else if (e.type === "pointerup" && pressed_at) {
      // What came meanwhile (a pill in front of the tabs as a run starts) moves it again: the release follows it, so
      // GPUI's click has its press and release on the same thing.
      const { find, before } = pressed_at
      settle()
      shift = follow(e, find, before) ?? shift
    }
    if (e.type === "pointerup" || e.type === "pointercancel") pressed_at = null
    const [dx, dy] = shift ?? [0, 0]
    if (e.type === "pointerup" || e.type === "pointercancel") shift = null
    if (!dx && !dy) return c.dispatchEvent(new e.constructor(e.type, e))
    const init = {}
    for (const k of ["bubbles", "cancelable", "composed", "detail", "screenX", "screenY", "button", "buttons", "ctrlKey", "shiftKey", "altKey", "metaKey"])
      init[k] = e[k]
    for (const k of ["pointerId", "width", "height", "pressure", "tiltX", "tiltY", "pointerType", "isPrimary"]) init[k] = e[k]
    return c.dispatchEvent(
      new e.constructor(e.type, {
        ...init,
        clientX: e.clientX + dx,
        clientY: e.clientY + dy,
      }),
    )
  }
  // On both layers.
  const listen = (type, f, options) => {
    root.addEventListener(type, f, options)
    over.addEventListener(type, f, options)
  }
  // What a script's pointer event with no point was made with, to make it at the element's centre.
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
  // A press on a field's label (not on a control in it) gives the field the keyboard once it's released, as a click
  // on a <label> does (the click itself lands on the canvas, which captures the pointer).
  let labelled = null
  for (const type of ["pointerdown", "pointermove", "pointerup", "pointercancel"])
    listen(type, (e) => {
      if (type === "pointerdown") {
        const t = e.target
        let label = null
        for (let el = t instanceof Element ? t : null; el && el !== root && el !== over; el = el.parentElement) {
          if (el.matches("input, textarea, button, [role]")) break
          if (el.tagName === "LABEL") {
            label = el
            break
          }
        }
        labelled = label?.querySelector("input:not([type=checkbox]):not([type=radio]), textarea") ?? null
        // The page scrolled the mirror's layer to show it, and its scroll event hasn't come yet: the layer goes back
        // now (below, the scroll it asked for), and the press lands where the element is then (`send`).
        const [dx, dy] = [root.scrollLeft, root.scrollTop]
        if (dx || dy) layerScrolled(dx, dy)
        const r = recOf(t)
        if (r?.hid && r.mask && reveal(r, e)) return
      }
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
  const releaseLabel = () => {
    const field = labelled
    labelled = null
    if (field?.isConnected) field.focus({ preventScroll: true })
  }
  doc.addEventListener("pointerup", releaseLabel)
  // The rest of a press that moved (`send`) lands where the element was, which may now be the bare canvas or another
  // page element, not the mirror: it goes through `send` too, so it follows the element.
  for (const type of ["pointermove", "pointerup", "pointercancel"])
    doc.addEventListener(
      type,
      (e) => {
        if (!pressed_at || !e.isTrusted || root.contains(e.target) || over.contains(e.target)) return
        e.stopImmediatePropagation()
        send(e)
        if (type !== "pointermove") {
          // As the listeners this event no longer reaches would have.
          releaseLabel()
          settle()
        }
      },
      true,
    )
  listen("pointerover", (e) => {
    if (root.contains(e.relatedTarget) || over.contains(e.relatedTarget)) return
    canvas()?.dispatchEvent(new PointerEvent("pointerenter", e))
  })
  listen("mousedown", (e) => e.preventDefault())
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
  listen("click", (e) => {
    const t = e.target
    const toggles = t instanceof HTMLInputElement && (t.type === "checkbox" || t.type === "radio")
    const picks = t instanceof HTMLInputElement && t.type === "color"
    if (!toggles && !picks) e.preventDefault()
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
      flushScrolls()
      canvas()?.dispatchEvent(new PointerEvent("pointerdown", { ...at, buttons: 1 }))
      canvas()?.dispatchEvent(new PointerEvent("pointerup", { ...at, buttons: 0 }))
    }
  })
  listen("contextmenu", (e) => {
    e.preventDefault()
    send(e)
  })
  // A node that doesn't show (scrolled out of its list) keeps its box, past the window or its list's edge, so a script
  // scrolling it into view (Playwright's click, scrollIntoView) scrolls the mirror, which doesn't scroll at all: GPUI is
  // sent that scroll as the wheel over the nearest of its ancestors that shows, and draws it where it now is.
  // How far `r`'s scroller scrolls to show all of it, with some of its neighbours.
  const into = (r) => {
    const m = r.mask
    const pad = (n) => Math.min(24, n / 4)
    const dy = r.y + r.h > m.y + m.h ? r.y + r.h - (m.y + m.h) + pad(m.h) : r.y < m.y ? r.y - m.y - pad(m.h) : 0
    const dx = r.x + r.w > m.x + m.w ? r.x + r.w - (m.x + m.w) + pad(m.w) : r.x < m.x ? r.x - m.x - pad(m.w) : 0
    return [dx, dy]
  }
  const wheelAt = (box, dx, dy) => {
    const x = Math.min(Math.max(box.x + box.w / 2, 1), innerWidth - 1)
    const y = Math.min(Math.max(box.y + box.h / 2, 1), innerHeight - 1)
    // GPUI scrolls what the pointer is over, as it last moved.
    const at = { clientX: x, clientY: y, bubbles: true, cancelable: true }
    canvas()?.dispatchEvent(new PointerEvent("pointermove", { ...at, pointerId: 1, pointerType: "mouse", isPrimary: true }))
    canvas()?.dispatchEvent(new WheelEvent("wheel", { ...at, deltaX: dx, deltaY: dy, deltaMode: 0 }))
  }
  // A press on a node scrolled out of its scroller: the wheel over the scroller shows it (GPUI draws at once, as
  // `settle` has it), and the press lands where it is then, the rest of the gesture moved as far.
  function reveal(r, e) {
    const [dx, dy] = into(r)
    if (!dx && !dy) return false
    flushScrolls()
    wheelAt(r.mask, dx, dy)
    settle()
    const box = r.el.getBoundingClientRect()
    const by = [box.left + box.width / 2 - e.clientX, box.top + box.height / 2 - e.clientY]
    // As `send`'s press: its release follows the element, from where the press was aimed.
    const el = r.el
    pressed_at = { find: () => (el.isConnected ? el : null), before: { left: box.left - by[0], top: box.top - by[1] } }
    shift = by
    const init = {}
    for (const k of ["bubbles", "cancelable", "composed", "detail", "screenX", "screenY", "button", "buttons", "ctrlKey", "shiftKey", "altKey", "metaKey"])
      init[k] = e[k]
    for (const k of ["pointerId", "width", "height", "pressure", "tiltX", "tiltY", "pointerType", "isPrimary"]) init[k] = e[k]
    canvas()?.dispatchEvent(new e.constructor(e.type, { ...init, clientX: e.clientX + by[0], clientY: e.clientY + by[1] }))
    return true
  }
  function layerScrolled(dx, dy) {
    root.scrollLeft = 0
    root.scrollTop = 0
    const inView = (r) => r.x - dx < innerWidth && r.x + r.w - dx > 0 && r.y - dy < innerHeight && r.y + r.h - dy > 0
    let target = null
    for (const r of recs.values())
      if (r.hid && r.el.isConnected && inView(r)) {
        target = r
        break
      }
    // Over what it's drawn inside (its scroller, as its content mask has it), else the nearest of its ancestors that
    // shows.
    let box = target?.mask ?? null
    for (let el = target?.el.parentElement; !box && el && el !== root; el = el.parentElement) {
      const r = byEl.get(el)
      if (r && !r.hid) box = r
    }
    box ??= { x: 0, y: 0, w: innerWidth, h: innerHeight }
    const x = Math.min(Math.max(box.x + box.w / 2, 1), innerWidth - 1)
    const y = Math.min(Math.max(box.y + box.h / 2, 1), innerHeight - 1)
    // GPUI scrolls what the pointer is over, as it last moved.
    const at = { clientX: x, clientY: y, bubbles: true, cancelable: true }
    canvas()?.dispatchEvent(new PointerEvent("pointermove", { ...at, pointerId: 1, pointerType: "mouse", isPrimary: true }))
    canvas()?.dispatchEvent(new WheelEvent("wheel", { ...at, deltaX: dx, deltaY: dy, deltaMode: 0 }))
    // As far as shows all of it, where its scroller is known.
    if (target?.mask) {
      const [mx, my] = into(target)
      if (Math.abs(my) > Math.abs(dy) || Math.abs(mx) > Math.abs(dx)) wheelAt(target.mask, mx - dx, my - dy)
    }
  }
  root.addEventListener("scroll", () => {
    const [dx, dy] = [root.scrollLeft, root.scrollTop]
    if (!dx && !dy) return
    layerScrolled(dx, dy)
  })
  listen(
    "wheel",
    (e) => {
      e.preventDefault()
      send(e)
    },
    { passive: false },
  )
  // A task dragged the HTML5 way (a script's DragEvents carrying "text/task-id", as the React board's cards are
  // dragged): GPUI's cards are dragged with the pointer, so a drop of one on the mirror is made as that drag, from the
  // task's card to the drop's point (the target's centre when the event has none), and the rest of it is left out.
  const taskOf = (e) => (e.dataTransfer?.types.includes("text/task-id") ? e.dataTransfer.getData("text/task-id") : "")
  const pointer = (type, x, y, buttons) =>
    canvas()?.dispatchEvent(
      new PointerEvent(type, {
        clientX: x,
        clientY: y,
        bubbles: true,
        cancelable: true,
        pointerId: 1,
        pointerType: "mouse",
        isPrimary: true,
        button: 0,
        buttons,
      }),
    )
  const dragTask = (id, e) => {
    const src = [...root.querySelectorAll("[data-task]")].find((el) => el.getAttribute("data-task") === id)
    if (!src) return
    const from = src.getBoundingClientRect()
    const box = e.target.getBoundingClientRect()
    const [x0, y0] = [from.left + Math.min(20, from.width / 2), from.top + from.height / 2]
    const [x1, y1] = e.clientX || e.clientY ? [e.clientX, e.clientY] : [box.left + box.width / 2, box.top + box.height / 2]
    pointer("pointermove", x0, y0, 0)
    pointer("pointerdown", x0, y0, 1)
    for (let i = 1; i <= 8; i++) pointer("pointermove", x0 + ((x1 - x0) * i) / 8, y0 + ((y1 - y0) * i) / 8, 1)
    pointer("pointerup", x1, y1, 0)
    settle()
  }
  for (const type of ["dragstart", "dragend"]) root.addEventListener(type, (e) => taskOf(e) && e.preventDefault())
  for (const type of ["dragenter", "dragover", "dragleave", "drop"])
    listen(type, (e) => {
      if (type === "dragover" || type === "drop") e.preventDefault()
      const task = taskOf(e)
      if (task) {
        if (type === "drop") dragTask(task, e)
      } else if (!e.dataTransfer?.types.includes("Files")) {
        // Files are taken from the document's own events (composer.rs, extras.rs), which would hear this one again.
        send(e)
      }
    })
  // A key passed on to gpui_web's IME textarea; false when gpui_web cancelled it. On a touch screen (gpui_web's
  // `pointer: coarse`) it leaves Enter to the textarea, for the keyboard's sake, and takes the textarea's
  // `beforeinput` as the key: an Enter not cancelled is followed by the one the browser would make of it there.
  const touch = matchMedia("(pointer: coarse)").matches
  const toIme = (target, e) => {
    if (!target.dispatchEvent(new KeyboardEvent(e.type, e))) return false
    if (!touch || e.type !== "keydown" || e.key !== "Enter" || e.ctrlKey || e.metaKey || e.altKey) return true
    const inputType = e.shiftKey ? "insertLineBreak" : "insertParagraph"
    return target.dispatchEvent(new InputEvent("beforeinput", { inputType, bubbles: true, cancelable: true }))
  }
  const keys = (e) => {
    const r = recOf(e.target)
    if (r?.field && e.type === "keydown" && editsText(e)) return
    // A key an input method takes (its composition's, Enter committing it) is the input method's, as it is in a field
    // of the React page: GPUI doesn't see it.
    if (r?.field && (r.composing || e.isComposing || e.keyCode === 229)) return
    // Enter and Space on a mirror button click it (above), or GPUI does where it has the focus itself (a click at a
    // card's centre could be on a button in it; a select, open or not, picks or opens with them).
    const presses = e.key === "Enter" || e.key === " "
    const own = !!r && !r.field && r.focused
    if (!r?.field && !own && e.target instanceof HTMLButtonElement && presses) return
    const target = ime()
    if (!target) return
    const handled = !toIme(target, e)
    // Tab leaves a field as it does any page's, unless GPUI took it.
    if (handled || (r?.field && e.key !== "Tab") || (own && presses)) e.preventDefault()
  }
  listen("keydown", keys)
  listen("keyup", keys)
  // A key sent to the window itself (a script's `dispatchEvent(window, …)`, which a React page's window listeners
  // hear) goes to GPUI as one at the canvas does.
  for (const type of ["keydown", "keyup"])
    window.addEventListener(type, (e) => {
      if (e.target !== window) return
      const target = ime()
      if (target && !target.dispatchEvent(new KeyboardEvent(e.type, e))) e.preventDefault()
    })
  // With nothing focused (the IME textarea out of the page), the page's keys go to GPUI as they would through it.
  for (const type of ["keydown", "keyup"])
    doc.addEventListener(
      type,
      (e) => {
        if (e.target !== doc.body && e.target !== doc.documentElement) return
        const target = ime()
        if (!target || target.isConnected) return
        if (!toIme(target, e)) e.preventDefault()
      },
      true,
    )
}
