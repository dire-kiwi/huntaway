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
    // Scrolled out of its scroller, it keeps its box (as a page's element does, which a check finds visible and
    // scrolls into view to act on): `reveal` is where it is and the scroller's box.
    let { w, h } = n
    r.reveal = null
    if (n.b && n.m && (!w || !h)) {
      const [bx, by, bw, bh] = n.b
      const [mx, my, mw, mh] = n.m
      if (bw > 0 && bh > 0 && mw >= 24 && mh >= 24) {
        w = bw
        h = bh
        r.reveal = { x: bx, y: by, w: bw, h: bh, mask: { x: mx, y: my, w: mw, h: mh } }
      }
    }
    // A node's own `style` (a highlighted run's colour, which a check reads) after where it is.
    const own = n.a?.find(([k]) => k === "style")?.[1]
    const css = `left:${n.x - parent.x}px;top:${n.y - parent.y}px;width:${w}px;height:${h}px${own ? `;${own}` : ""}`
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
    for (const [k, v] of n.a ?? []) if (k !== "style") wanted.set(k, v)
    for (const k of [...r.attrs.keys()]) if (!wanted.has(k)) setAttr(r, k, null)
    for (const [k, v] of wanted) setAttr(r, k, v)
    if (n.t === "input" && (n.ty === "checkbox" || n.ty === "radio")) r.el.checked = !!n.c
    // React renders a text area with the text it mounts with as its content (its default value), which a check's
    // getByText finds: the mirror's does too, as it's made.
    if (r.field && r.tag === "textarea" && r.value === undefined) r.el.textContent = n.v ?? ""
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
    const top = { el: root, x: 0, y: 0, text: null }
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
    // `locator("textarea").first()` is the first field shown, not the IME's.
    const t = ime()
    if (t && t.compareDocumentPosition(root) & Node.DOCUMENT_POSITION_FOLLOWING) t.before(root)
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
  const wheel = (m, deltaX, deltaY) =>
    canvas()?.dispatchEvent(
      new WheelEvent("wheel", { clientX: m.x + m.w / 2, clientY: m.y + m.h / 2, deltaX, deltaY, deltaMode: 0, bubbles: true, cancelable: true }),
    )
  // A press on an element scrolled out of its scroller scrolls it in (the wheel over the scroller, which GPUI
  // draws at once, as `settle` has it) and lands where it is then; the rest of the gesture is moved as far.
  let shift = null
  const moved = (e) => new e.constructor(e.type, { ...pointerInit(e), clientX: e.clientX + shift.dx, clientY: e.clientY + shift.dy })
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
  function reveal(r, e) {
    const b = r.reveal
    const m = b.mask
    const pad = Math.min(24, m.h / 4)
    const dy = b.y + b.h > m.y + m.h ? b.y + b.h - (m.y + m.h) + pad : b.y < m.y ? b.y - m.y - pad : 0
    const padX = Math.min(24, m.w / 4)
    const dx = b.x + b.w > m.x + m.w ? b.x + b.w - (m.x + m.w) + padX : b.x < m.x ? b.x - m.x - padX : 0
    if (!dx && !dy) return false
    wheel(m, dx, dy)
    const box = r.el.getBoundingClientRect()
    shift = { dx: box.left + box.width / 2 - e.clientX, dy: box.top + box.height / 2 - e.clientY }
    canvas()?.dispatchEvent(moved(e))
    return true
  }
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
  for (const type of ["pointerdown", "pointermove", "pointerup", "pointercancel"])
    root.addEventListener(type, (e) => {
      if (type === "pointerdown") {
        shift = null
        const r = recOf(e.target)
        // GPUI may have drawn since the mirror took its frame in (an answer came, rows moved): the press goes where
        // the element pressed is now.
        const was = r?.el.getBoundingClientRect()
        // The page scrolled the mirror's layer to show it, and its scroll event hasn't come yet: the layer goes back
        // now, and the press lands where the element is then (below).
        if (root.scrollTop || root.scrollLeft) {
          root.scrollTop = 0
          root.scrollLeft = 0
        }
        settle()
        if (r && was && r.el.isConnected) {
          const now = r.el.getBoundingClientRect()
          if (now.width && (now.left !== was.left || now.top !== was.top)) shift = { dx: now.left - was.left, dy: now.top - was.top }
        }
        if (r?.reveal && reveal(r, e)) return
        if (shift) {
          canvas()?.dispatchEvent(moved(e))
          return
        }
      }
      send(e)
    })
  // An element out of the window's view is scrolled into it by its page (a check's click): the mirror's layer is what
  // scrolls, which is put back as the scroller most of the elements now in view are in scrolls as far.
  root.addEventListener("scroll", () => {
    const dy = root.scrollTop
    const dx = root.scrollLeft
    if (!dx && !dy) return
    root.scrollTop = 0
    root.scrollLeft = 0
    const by = new Map()
    for (const r of recs.values()) {
      const v = r.reveal
      if (!v || v.y + v.h < dy || v.y > dy + innerHeight) continue
      const k = `${v.mask.x},${v.mask.y},${v.mask.w},${v.mask.h}`
      by.set(k, { n: (by.get(k)?.n ?? 0) + 1, m: v.mask })
    }
    let best = null
    for (const v of by.values()) if (!best || v.n > best.n) best = v
    if (best) wheel(best.m, dx, dy)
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
