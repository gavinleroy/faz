import { defineConfig } from "vite";
import solid from "vite-plugin-solid";

// Dev loop: run `faz web --port 7343` for the API, then `pnpm dev` here —
// vite serves the SPA with hot reload and proxies API + socket through.
export default defineConfig({
  plugins: [solid()],
  server: {
    proxy: {
      "/api": "http://127.0.0.1:7343",
      "/ws": { target: "ws://127.0.0.1:7343", ws: true },
    },
  },
});
