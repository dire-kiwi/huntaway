import { defineConfig } from "vite-plus"

export default defineConfig({ test: { name: "plugin-host", include: ["src/**/*.test.ts"] } })
