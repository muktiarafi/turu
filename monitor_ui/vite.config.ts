import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig, type Plugin } from "vite";
import staticAssets from "./static-assets.json" with { type: "json" };

const rootDir = path.dirname(fileURLToPath(import.meta.url));
const staticAssetsDir = path.resolve(rootDir, "../bot/assets/monitor");

const STATIC_DEV_FILES: Record<string, { file: string; type: string }> =
  staticAssets;

const FONT_LICENSE_BANNER =
  "/* Archivo, (c) The Archivo Project Authors, SIL Open Font License 1.1: url(/assets/archivo-OFL.txt) */\n";

/**
 * Serves Turu's shared static assets (font, icons, manifest, service worker) from
 * `bot/assets/monitor/` during `vite dev` without duplicating binary files into `monitor_ui/`.
 */
function turuStaticAssetsPlugin(): Plugin {
  return {
    name: "turu-static-assets",
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        if (req.method !== "GET" && req.method !== "HEAD") {
          next();
          return;
        }
        const pathname = req.url?.split("?")[0] ?? "";
        const entry = Object.hasOwn(STATIC_DEV_FILES, pathname)
          ? STATIC_DEV_FILES[pathname]
          : undefined;
        if (!entry) {
          next();
          return;
        }
        const filePath = path.join(staticAssetsDir, entry.file);
        if (!fs.existsSync(filePath)) {
          next();
          return;
        }
        res.statusCode = 200;
        res.setHeader("Content-Type", entry.type);
        if (req.method === "HEAD") {
          res.end();
          return;
        }
        const stream = fs.createReadStream(filePath);
        stream.on("error", (err) => {
          if (!res.headersSent) {
            next(err);
          } else {
            res.destroy(err);
          }
        });
        stream.pipe(res);
      });
    },
  };
}

/**
 * Preserves the Archivo SIL OFL 1.1 license notice and `/assets/archivo-OFL.txt` reference
 * in the emitted `assets/style.css` after LightningCSS strips CSS comments during minification.
 */
function preserveFontLicensePlugin(): Plugin {
  return {
    name: "turu-preserve-font-license",
    enforce: "post",
    generateBundle(_options, bundle) {
      const cssAsset = bundle["assets/style.css"];
      if (cssAsset?.type === "asset" && typeof cssAsset.source === "string") {
        cssAsset.source = FONT_LICENSE_BANNER + cssAsset.source;
      }
    },
  };
}

export default defineConfig({
  plugins: [svelte(), turuStaticAssetsPlugin(), preserveFontLicensePlugin()],
  base: "/",
  publicDir: false,
  server: {
    fs: {
      // Allow importing shared Rust/UI contracts from bot/src/monitor/contracts.json.
      allow: [rootDir, path.resolve(rootDir, "../bot/src/monitor")],
    },
    proxy: {
      "/api": {
        target: process.env.TURU_MONITOR_URL ?? "http://127.0.0.1:9021",
        changeOrigin: false,
      },
    },
  },
  build: {
    // Emit deterministic compiled assets into `bot/assets/monitor/dist/` for zero-Node Rust builds.
    outDir: "../bot/assets/monitor/dist",
    emptyOutDir: true,
    cssCodeSplit: false,
    assetsInlineLimit: 0,
    modulePreload: false,
    sourcemap: false,
    rollupOptions: {
      output: {
        entryFileNames: "assets/app.js",
        chunkFileNames: "assets/[name].js",
        assetFileNames: (info) =>
          info.names?.some((name) => name.endsWith(".css"))
            ? "assets/style.css"
            : "assets/[name][extname]",
        manualChunks: undefined,
      },
    },
  },
});
