import { fileURLToPath, URL } from "node:url";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

const host = process.env.TAURI_DEV_HOST;

// https://v2.tauri.app/start/frontend/vite/
// `--mode server` (npm run build:web) builds the UI kvistcode-server serves at /desktop/.
export default defineConfig(({ mode }) => {
  const server = mode === "server";
  return {
    plugins: [react(), tailwindcss()],
    base: server ? "/desktop/" : "/",
    define: server ? { "import.meta.env.VITE_KVISTCODE_HOST": JSON.stringify("server") } : {},
    resolve: {
      alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) },
    },
    clearScreen: false,
    envPrefix: ["VITE_", "TAURI_ENV_*"],
    server: {
      port: 1420,
      strictPort: true,
      host: host || false,
      hmr: host ? { protocol: "ws", host, port: 1421 } : undefined,
      watch: { ignored: ["**/src-tauri/**"] },
    },
    build: {
      outDir: server ? "dist-web" : "dist",
      target: process.env.TAURI_ENV_PLATFORM === "windows" ? "chrome105" : "safari15",
      minify: !process.env.TAURI_ENV_DEBUG,
      sourcemap: !!process.env.TAURI_ENV_DEBUG,
      chunkSizeWarningLimit: 1500,
    },
  };
});
