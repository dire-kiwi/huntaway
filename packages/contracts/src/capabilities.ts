export const PROTOCOL = 1

export const Capability = {
  readOnly: "read_only",
  settingsSync: "settings_sync",
  mesh: "mesh",
  devicePairing: "device_pairing",
  images: "images",
  projectAssistants: "project_assistants",
} as const
export type Capability = (typeof Capability)[keyof typeof Capability]
