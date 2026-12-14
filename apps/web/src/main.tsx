import { RegistryContext } from "@effect/atom-react"
import { StrictMode } from "react"
import { createRoot } from "react-dom/client"
import { App } from "./App"
import { startNotifications } from "./components/layout/notifier"
import { startPush } from "./components/layout/push"
import { setUpViewport } from "./narrow"
import { startAuth } from "./state/auth"
import { registry } from "./state/registry"
import { setUpTint } from "./theme"

startAuth()
setUpViewport()
setUpTint()
startNotifications()
startPush()

const root = document.getElementById("root")
if (root)
  createRoot(root).render(
    <StrictMode>
      <RegistryContext.Provider value={registry}>
        <App />
      </RegistryContext.Provider>
    </StrictMode>,
  )
