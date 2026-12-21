// SPDX-License-Identifier: AGPL-3.0-or-later
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Tauri expects a fixed port and ignores changes inside src-tauri.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  // The map library's worker is an ES module.
  worker: { format: "es" },
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
    // The privacy statement is one file at the top of the repository, shown in Settings.
    fs: { allow: [".."] },
  },
});
