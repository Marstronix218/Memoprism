import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { defineConfig, type Plugin } from "vite";
import { firefoxManifest } from "./src/build/manifest";

/** Replaces the copied Chromium manifest with its Firefox derivative. */
function firefoxManifestPlugin(outDir: string): Plugin {
  return {
    name: "hushprism-firefox-manifest",
    apply: "build",
    writeBundle() {
      const chromium = JSON.parse(
        readFileSync(resolve(__dirname, "public/manifest.json"), "utf8")
      ) as Record<string, unknown>;
      writeFileSync(
        resolve(outDir, "manifest.json"),
        `${JSON.stringify(firefoxManifest(chromium), null, 2)}\n`
      );
    }
  };
}

// `vite build` targets Chrome, Brave and Edge in dist/;
// `vite build --mode firefox` targets Firefox in dist-firefox/.
export default defineConfig(({ mode }) => {
  const firefox = mode === "firefox";
  const outDir = resolve(__dirname, firefox ? "dist-firefox" : "dist");
  return {
    plugins: firefox ? [firefoxManifestPlugin(outDir)] : [],
    build: {
      emptyOutDir: true,
      outDir,
      rollupOptions: {
        input: {
          background: resolve(__dirname, "src/background.ts"),
          popup: resolve(__dirname, "popup.html"),
          options: resolve(__dirname, "options.html")
        },
        output: {
          entryFileNames: (chunk) =>
            chunk.name === "background" ? "background.js" : "assets/[name]-[hash].js",
          chunkFileNames: "assets/[name]-[hash].js",
          assetFileNames: "assets/[name]-[hash][extname]"
        }
      }
    }
  };
});
