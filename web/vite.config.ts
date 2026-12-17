import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// In development the app is served by Vite; `/config.json` and `/faucet`
// come from `ferrox-demo serve` (port 3000), which also serves the built
// app in the demo.
const demoServer = process.env.FERROX_DEMO_SERVER ?? "http://127.0.0.1:3000";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  server: {
    port: 5173,
    // The IDL lives in ../idl and is imported directly.
    fs: { allow: [".."] },
    proxy: {
      "/config.json": demoServer,
      "/faucet": demoServer,
    },
  },
  build: {
    target: "es2022",
    chunkSizeWarningLimit: 1200,
  },
});
