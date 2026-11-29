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
/* A scroller's element scrolls its content (its descendants, placed in it), as big as GPUI's. */
#huntaway-a11y [data-a11y-scroll] { scrollbar-width: none; }
#huntaway-a11y [data-a11y-scroll]::after { content: ""; position: absolute; left: 0; top: 0; width: var(--sw); height: var(--sh);
  pointer-events: none; }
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
  const byEl = new WeakMap() // element -> rec
  let frame = 0
  const pending = [] // requests GPUI was too busy to take
  // The field whose mirror the page focused (a script's focus(), Playwright's fill): it keeps the keyboard while its
  // field has GPUI's, though gpui_web takes it for its IME textarea as the field is focused. A press anywhere ends it.
  let owner = null
  let refocusing = false
  doc.addEventListener("pointerdown", () => (owner = null), true)
  // What the last press was on (null after a key), and the field GPUI's focus was on in the last frame.
  let pressed = null
  let gpuiField = null
  doc.addEventListener("pointerdown", (e) => (pressed = e.target), true)
  doc.addEventListener("keydown", () => (pressed = null), true)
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
    // Not taken yet: the frames GPUI draws meanwhile don't count against it (a field's focus asked during an event
    // GPUI was still handling would be given back to the IME textarea before GPUI had it).
    if (!done) {
      r.asked = Infinity
      pending.push([r, [r.path, kind, text, start, end]])
    }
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
    // What it's drawn inside (its scroller), where it doesn't show: a press on it, or a scroll to it, wheels there.
    r.mask = n.hid && n.m && n.m[2] >= 24 && n.m[3] >= 24 && n.w > 0 && n.h > 0 ? { x: n.m[0], y: n.m[1], w: n.m[2], h: n.m[3] } : null
    // One scrolled out of a scroller the mirror doesn't have takes a press (which scrolls it in, below) under everything
    // that shows, so it can't stand over what does; one that doesn't show for another reason takes none.
    const hidden = n.hid ? (r.mask ? ";z-index:-1" : ";pointer-events:none") : ""
    const own = (n.a ?? []).find(([k]) => k === "style")?.[1]
    let css = `left:${n.x - parent.x + sx}px;top:${n.y - parent.y + sy}px;width:${n.w}px;height:${n.h}px${own ? `;${own}` : ""}${hidden}`
    if (r.scroll) css += `;overflow:auto;--sw:${r.scroll[2]}px;--sh:${r.scroll[3]}px`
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
    if (r.scroll) wanted.set("data-a11y-scroll", true)
    for (const [k, v] of n.a ?? []) if (k !== "style") wanted.set(k, v)
    for (const k of [...r.attrs.keys()]) if (!wanted.has(k)) setAttr(r, k, null)
    for (const [k, v] of wanted) setAttr(r, k, v)
    if (n.t === "input" && (n.ty === "checkbox" || n.ty === "radio")) r.el.checked = !!n.c
    // React renders a text area with the text it mounts with as its content (its default value), which a check's
    // getByText finds: the mirror's does too, as it's made.
    // Its caret at the end, as a value set (below) leaves it, which is where a focus() puts the field's typing.
    if (r.field && r.tag === "textarea" && r.value === undefined) {
      r.el.textContent = n.v ?? ""
      r.el.setSelectionRange(r.el.value.length, r.el.value.length)
    }
    if (r.field && n.v !== r.value) {
      r.value = n.v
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

  function update(json) {
    const tree = JSON.parse(json)
    frame = tree.frame
    const placed = []
    const seen = new Set()
    const cursor = new Map() // parent element -> the child last put in it
    const top = { el: root, x: 0, y: 0, text: null, scroll: null }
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
    // Before gpui_web's IME textarea, as the React page's fields come before anything after them: a check's
    // `locator("textarea").first()` is the first field shown, not the IME's. Not while either has the keyboard, which
    // the move would take from it.
    const t = ime()
    const active = doc.activeElement
    if (t && active !== t && !root.contains(active) && t.compareDocumentPosition(root) & Node.DOCUMENT_POSITION_FOLLOWING)
      t.before(root)
    for (const [path, r] of recs)
      if (!seen.has(path)) {
        r.el.remove()
        recs.delete(path)
      }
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
    root.dataset.frame = String(frame)
    doc.body.dataset.a11y = String(frame)
    // The keyboard follows GPUI's focus: a field's mirror keeps it only while its field has GPUI's (once GPUI has
    // drawn since it was asked), and a focus lost with its element goes back to the IME textarea.
    if (owner && (!owner.el.isConnected || (!owner.focused && frame > owner.asked))) owner = null
    // A field GPUI gave the keyboard to by itself (a page shortcut such as "/", Tab, a dialog's first field) has the
    // page's focus too, as the React page's field would (document.activeElement is it); one pressed on keeps it with
    // the IME textarea, which a user's typing goes through.
    const field = [...recs.values()].find((r) => r.field && r.focused && r.el.isConnected) ?? null
    if (field && field !== gpuiField && !owner && !(pressed instanceof Node && field.el.contains(pressed))) {
      owner = field
      field.asked = frame
    }
    gpuiField = field
    // An element that keeps the keyboard itself (a menu's item) has the page's focus while it has GPUI's, unless a
    // field does; keys on it go on to GPUI (`keys` below).
    const held = !owner && placed.findLast((r) => r.focused && !r.field)
    if (held && doc.activeElement !== held.el) {
      const a = doc.activeElement
      if (!a || a === doc.body || a === ime() || (root.contains(a) && !recOf(a)?.field)) {
        if (!held.el.hasAttribute("tabindex")) held.el.setAttribute("tabindex", "-1")
        held.el.focus({ preventScroll: true })
      }
    }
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
    while (pending.length) {
      const [r, args] = pending[0]
      if (!request(...args)) break
      r.asked = frame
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
      r.synced = [x, y]
      ask(r, "scroll", "", Math.max(0, Math.round(x)), Math.max(0, Math.round(y)))
      moved = true
    }
    if (moved) settle()
  }
  const send = (e) => {
    const c = canvas()
    if (!c) return true
    if (e.type === "pointerdown" || e.type === "contextmenu") flushScrolls()
    return c.dispatchEvent(new e.constructor(e.type, e))
  }
  // A press goes where its element is after GPUI's latest frame (an answer came, rows moved since the mirror took
  // its frame in); the rest of the gesture is moved as far.
  let shift = null
  const pointerInit = (e) => ({
    bubbles: true,
    cancelable: true,
    pointerId: e.pointerId,
    pointerType: e.pointerType,
    isPrimary: e.isPrimary,
    button: e.button,
    buttons: e.buttons,
    detail: e.detail,
    shiftKey: e.shiftKey,
    ctrlKey: e.ctrlKey,
    altKey: e.altKey,
    metaKey: e.metaKey,
  })
  const moved = (e) => new e.constructor(e.type, { ...pointerInit(e), clientX: e.clientX + shift.dx, clientY: e.clientY + shift.dy })
  for (const type of ["pointermove", "pointerup", "pointercancel"])
    doc.addEventListener(
      type,
      (e) => {
        if (!shift || !e.isTrusted) return
        e.stopImmediatePropagation()
        canvas()?.dispatchEvent(moved(e))
        if (type !== "pointermove") {
          shift = null
          // As `settle` would have, which this event no longer reaches.
          settle()
        }
      },
      true,
    )
  // A press on a field's label (not on a control in it) gives the field the keyboard once it's released, as a click
  // on a <label> does (the click itself lands on the canvas, which captures the pointer).
  let labelled = null
  for (const type of ["pointerdown", "pointermove", "pointerup", "pointercancel"])
    root.addEventListener(type, (e) => {
      if (type === "pointerdown") {
        shift = null
        const t = e.target
        let label = null
        for (let el = t instanceof Element ? t : null; el && el !== root; el = el.parentElement) {
          if (el.matches("input, textarea, button, [role]")) break
          if (el.tagName === "LABEL") {
            label = el
            break
          }
        }
        labelled = label?.querySelector("input:not([type=checkbox]):not([type=radio]), textarea") ?? null
        const r = recOf(t)
        const was = r?.el.getBoundingClientRect()
        // The page scrolled the mirror's layer to show it, and its scroll event hasn't come yet: the layer goes back
        // now (below, the scroll it asked for), and the press lands where the element is then.
        const [dx, dy] = [root.scrollLeft, root.scrollTop]
        if (dx || dy) layerScrolled(dx, dy)
        flushScrolls()
        settle()
        if (r && was && r.el.isConnected) {
          const now = r.el.getBoundingClientRect()
          if (now.width && (now.left !== was.left || now.top !== was.top)) shift = { dx: now.left - was.left, dy: now.top - was.top }
        }
        if (r?.hid && r.mask && reveal(r, e)) return
        if (shift) {
          canvas()?.dispatchEvent(moved(e))
          return
        }
      }
      send(e)
    })
  doc.addEventListener("pointerup", () => {
    const field = labelled
    labelled = null
    if (field?.isConnected) field.focus({ preventScroll: true })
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
      flushScrolls()
      canvas()?.dispatchEvent(new PointerEvent("pointerdown", { ...at, buttons: 1 }))
      canvas()?.dispatchEvent(new PointerEvent("pointerup", { ...at, buttons: 0 }))
    }
  })
  root.addEventListener("contextmenu", (e) => {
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
    wheelAt(r.mask, dx, dy)
    settle()
    const box = r.el.getBoundingClientRect()
    shift = { dx: box.left + box.width / 2 - e.clientX, dy: box.top + box.height / 2 - e.clientY }
    canvas()?.dispatchEvent(moved(e))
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
  root.addEventListener(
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
    root.addEventListener(type, (e) => {
      if (type === "dragover" || type === "drop") e.preventDefault()
      const task = taskOf(e)
      if (!task) send(e)
      else if (type === "drop") dragTask(task, e)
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
