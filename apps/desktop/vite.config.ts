import { readFileSync } from "node:fs";
import { fileURLToPath, URL } from "node:url";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig, type Plugin } from "vite";

const host = process.env.TAURI_DEV_HOST;

const src = (p: string) => fileURLToPath(new URL(`./src/${p}`, import.meta.url));

/**
 * The web build (`--mode server`) loads over the network, so pieces of the startup bundle that the
 * first screen doesn't show are swapped for a `*.lazy.tsx` stand-in with the same exports, which
 * loads the real module on first use. The desktop app keeps its single startup bundle (read from
 * disk, nothing to gain) and never sees the stand-ins.
 */
const LAZY_SWAPS = [
  "components/agent/SideChatDock.tsx", // the markdown stack
  "components/timeline/TurnDiffDialog.tsx", // the diff viewer
  "components/workspace/PreviewTab.tsx",
  "components/workspace/FilesTab.tsx",
  "components/board/Board.tsx",
  "components/NewProjectDialog.tsx", // and the model setup dialog
].map((p) => [src(p), src(p.replace(/\.tsx$/, ".lazy.tsx"))] as const);

function lazySwaps(): Plugin {
  const swaps = new Map<string, string>(LAZY_SWAPS);
  const standIns = new Set<string>(swaps.values());
  return {
    name: "kvistcode-lazy-swaps",
    enforce: "pre",
    async resolveId(source, importer, options) {
      // A stand-in loads the real module.
      if (!importer || standIns.has(importer.split("?")[0])) return null;
      const resolved = await this.resolve(source, importer, { ...options, skipSelf: true });
      return (resolved && swaps.get(resolved.id)) ?? null;
    },
  };
}

/**
 * The web build plays alert sounds in the page: copy the desktop app's sound files (the same ones
 * it plays) to `sounds/<pack>/<reason>.wav` in dist-web. The desktop build embeds them in Rust.
 */
function soundFiles(): Plugin {
  return {
    name: "kvistcode-sound-files",
    generateBundle() {
      for (const pack of ["soft", "glass", "classic"]) {
        for (const reason of ["permission", "done", "error"]) {
          const from = pack === "classic" ? `${reason}.wav` : `${pack}/${reason}.wav`;
          this.emitFile({
            type: "asset",
            fileName: `sounds/${pack}/${reason}.wav`,
            source: readFileSync(new URL(`./src-tauri/sounds/${from}`, import.meta.url)),
          });
        }
      }
    },
  };
}

// https://v2.tauri.app/start/frontend/vite/
// `--mode server` (npm run build:web) builds the UI kvistcode-server serves at /desktop/.
export default defineConfig(({ mode }) => {
  const server = mode === "server";
  return {
    plugins: [react(), tailwindcss(), ...(server ? [lazySwaps(), soundFiles()] : [])],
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
