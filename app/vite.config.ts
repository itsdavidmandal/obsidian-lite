import { defineConfig } from "vite";

// Tauri expects a fixed port; don't let Vite watch Rust build output (thousands of files).
export default defineConfig({
  clearScreen: false,
  build: { chunkSizeWarningLimit: 1000 }, // desktop app: the bundle loads from disk, not the network
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**"] } },
});
