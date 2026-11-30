// HE-141: the dev-only gallery's entry (gallery.html, served by `vp dev`; not in the production build).
// `?open=select|menu|modal` picks what's open over it.
import { StrictMode } from "react"
import { createRoot } from "react-dom/client"
import { Gallery, type Open } from "./Gallery"

const param = new URLSearchParams(window.location.search).get("open")
const open: Open = param === "select" || param === "menu" || param === "modal" ? param : null

const root = document.getElementById("root")
if (root)
  createRoot(root).render(
    <StrictMode>
      <Gallery open={open} />
    </StrictMode>,
  )
