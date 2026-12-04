// SPDX-License-Identifier: AGPL-3.0-or-later
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// The app as a web page on its sample flights, for the website: `npm run build:demo`.
// Written into the website's repository, which lies beside this one. Everything is addressed
// relative to the page, so it works from any folder; file names carry no hash, so a new
// build replaces the old files instead of leaving them behind.
export default defineConfig({
  plugins: [react()],
  base: "./",
  worker: {
    format: "es",
    rollupOptions: { output: { entryFileNames: "assets/[name].js", chunkFileNames: "assets/[name].js" } },
  },
  build: {
    outDir: "../../zipflight-landing/app",
    // The website keeps its sample videos in there.
    emptyOutDir: false,
    rollupOptions: {
      output: {
        entryFileNames: "assets/[name].js",
        chunkFileNames: "assets/[name].js",
        assetFileNames: "assets/[name][extname]",
      },
    },
  },
});
