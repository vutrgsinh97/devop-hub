import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    // Root-relative, so the config needs no Node path helpers.
    alias: { "@": "/src" },
  },
  server: {
    port: 5173,
    // The service refuses changes from other origins, so moving to a free port would not work.
    strictPort: true,
    // The UI is same-origin. Vite's default lets any localhost origin reach the proxied API.
    cors: false,
    proxy: {
      "/api": "http://127.0.0.1:7788",
    },
  },
});
