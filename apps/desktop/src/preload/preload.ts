import { contextBridge, ipcRenderer } from "electron"
import type { IpcRendererEvent } from "electron"

const isResult = (value: unknown): value is { readonly version?: string; readonly error?: string } => typeof value === "object" && value !== null

const listen = (channel: string, listener: (...args: Array<unknown>) => void) => {
  const relay = (_event: IpcRendererEvent, ...args: Array<unknown>) => {
    if (typeof listener === "function") listener(...args)
  }
  ipcRenderer.on(channel, relay)
  return () => {
    ipcRenderer.removeListener(channel, relay)
  }
}

const paneDebugger = {
  attach: (id: unknown): Promise<unknown> => ipcRenderer.invoke("huntaway:browser-debug", id),
  send: (id: unknown, method: unknown, params: unknown): Promise<unknown> => ipcRenderer.invoke("huntaway:browser-send", id, method, params),
  detach: (id: unknown) => ipcRenderer.send("huntaway:browser-undebug", id),
  onEvent: (listener: (id: unknown, method: unknown, params: unknown) => void) => listen("huntaway:browser-event", listener),
  onDetached: (listener: (id: unknown) => void) => listen("huntaway:browser-detached", listener),
}

if (process.isMainFrame) {
  const paneLocal = ipcRenderer.sendSync("huntaway:pane-local") === true
  contextBridge.exposeInMainWorld("huntawayDesktop", {
    setBadgeCount: (n: number) => ipcRenderer.send("huntaway:badge", n),
    browserPane: true,
    ...(paneLocal ? { paneDebugger, setBrowserProxy: (proxy: unknown): Promise<unknown> => ipcRenderer.invoke("huntaway:browser-proxy", proxy) } : {}),
    forwardPort: (address: unknown, port: unknown, host?: unknown): Promise<unknown> => ipcRenderer.invoke("huntaway:forward-port", address, port, host),
    openWindow: (path: unknown) => ipcRenderer.send("huntaway:open-window", String(path)),
    focus: () => ipcRenderer.send("huntaway:focus"),
    shellUpdateKind: (): unknown => ipcRenderer.sendSync("huntaway:shell-update-kind"),
    updateShell: (onProgress?: (progress: unknown) => void) => {
      const stop = listen("huntaway:update-shell-progress", (p) => onProgress?.(p))
      return ipcRenderer
        .invoke("huntaway:update-shell")
        .then((result: unknown) => {
          if (isResult(result) && typeof result.error === "string") throw new Error(result.error)
          return result
        })
        .finally(stop)
    },
    onServerProgress: (onProgress: (progress: unknown) => void) => listen("huntaway:server-progress", onProgress),
  })
} else {
  contextBridge.executeInMainWorld({
    func: () => {
      for (const name of ["RTCPeerConnection", "webkitRTCPeerConnection"]) Reflect.deleteProperty(window, name)
    },
  })
}
