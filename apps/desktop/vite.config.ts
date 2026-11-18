import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// Tauri loads the dev server on a fixed port and reads `dist` for a release build.
export default defineConfig({
  clearScreen: false,
  server: { host: "127.0.0.1", port: 1430, strictPort: true },
  build: { target: "safari17", outDir: "dist", emptyOutDir: true },
  plugins: [react(), tailwindcss()],
});
