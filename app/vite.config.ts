import { readFileSync, existsSync } from "node:fs";
import path from "node:path";
import { defaultClientConditions, defineConfig } from "vite";
import type { PluginOption } from "vite";
import react from "@vitejs/plugin-react";
import license from "rollup-plugin-license";
import { loadRnnoiseWasm } from "./scripts/rnnoiseWasm";
import { pageScript } from "./scripts/pageScriptPlugin.ts";
import { settingsRows } from "./scripts/settingsRowsPlugin.ts";

// onnxruntime-web may be nested under transformers.js or hoisted, so check both. The .mjs glue and
// .wasm must come from one install or it aborts.
const ORT_CANDIDATES = [
  "node_modules/@huggingface/transformers/node_modules/onnxruntime-web/dist",
  "node_modules/onnxruntime-web/dist",
];

const ORT_DIR = path.resolve(
  ORT_CANDIDATES.find((candidate) => existsSync(path.resolve(candidate))) ??
    ORT_CANDIDATES[0],
);

/** The two builds the workers import: `onnxruntime-web` and `onnxruntime-web/webgpu`. Each names the one runtime it
 * loads; the package holds others, which nothing asks for. */
const ORT_BUILDS = ["ort.min.mjs", "ort.webgpu.min.mjs"];

const ORT_FILES = [
  ...new Set(
    ORT_BUILDS.map((build) => path.join(ORT_DIR, build))
      .filter((build) => existsSync(build))
      .flatMap((build) => readFileSync(build, "utf8").match(/ort-wasm[\w.-]+(?=\.mjs)/g) ?? []),
  ),
].flatMap((name) => [`${name}.mjs`, `${name}.wasm`]);

if (ORT_FILES.length === 0) {
  throw new Error(
    `Could not find the onnxruntime-web assets. Looked in: ${ORT_CANDIDATES.join(", ")}`,
  );
}

function onnxRuntimeAssets(): PluginOption {
  return {
    name: "onnx-runtime-assets",
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const match = req.url?.match(/^\/ort\/([\w.-]+)$/);
        const name = match?.[1];
        if (!name || !ORT_FILES.includes(name)) return next();

        const file = path.join(ORT_DIR, name);
        if (!existsSync(file)) return next();

        res.setHeader(
          "Content-Type",
          name.endsWith(".wasm") ? "application/wasm" : "text/javascript",
        );
        // The pthread workers load from here, and a worker of an isolated page must carry the
        // page's embedder policy itself, or it is refused and the runtime waits on it forever.
        res.setHeader("Cross-Origin-Embedder-Policy", "credentialless");
        res.setHeader("Cross-Origin-Resource-Policy", "cross-origin");
        res.end(readFileSync(file));
      });
    },
    generateBundle() {
      for (const name of ORT_FILES) {
        const file = path.join(ORT_DIR, name);
        if (!existsSync(file)) continue;
        this.emitFile({
          type: "asset",
          fileName: `ort/${name}`,
          source: readFileSync(file),
        });
      }
    },
  };
}

/** RNNoise for the microphone, served and emitted as rnnoise/rnnoise.wasm beside the app. */
function rnnoiseAsset(): PluginOption {
  const fileName = "rnnoise/rnnoise.wasm";
  return {
    name: "rnnoise-asset",
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        if (req.url !== `/${fileName}`) return next();
        res.setHeader("Content-Type", "application/wasm");
        res.end(loadRnnoiseWasm());
      });
    },
    generateBundle() {
      this.emitFile({ type: "asset", fileName, source: loadRnnoiseWasm() });
    },
  };
}

/** Lists the licenses of everything the renderer bundle pulls in, next to the bundle itself. */
function rendererLicenses(): PluginOption {
  return {
    ...license({
      thirdParty: { output: { file: path.join(__dirname, "dist", "THIRD-PARTY-LICENSES-renderer.txt") } },
    }),
    apply: "build",
  };
}

export default defineConfig({
  plugins: [react(), settingsRows(), pageScript(), onnxRuntimeAssets(), rnnoiseAsset(), rendererLicenses()],
  base: "./",
  /** One React copy for every window. The splash and the main window load different entry URLs, and
   * a late re-optimization gives them different pre-bundle hashes, which is an "Invalid hook call". */
  resolve: {
    /** onnxruntime-web without its runtime inside, or Vite ships a second copy of each file in `ort/`. */
    conditions: ["onnxruntime-web-use-extern-wasm", ...defaultClientConditions],
    dedupe: ["react", "react-dom"],
    /** Prism's helper for `&amp;` needs a page in its browser version, and the code editor runs it in a worker. */
    alias: {
      "decode-named-character-reference": path.resolve(__dirname, "node_modules/decode-named-character-reference/index.js"),
    },
  },
  optimizeDeps: {
    /** Speech deps load only via dynamic imports in workers, which the crawler misses. Found late,
     * Vite re-hashes URLs and breaks running workers, so name them. React is named for the same
     * reason: discovered after the splash has loaded, it re-hashes and splits React across windows. */
    include: [
      "onnxruntime-web",
      "onnxruntime-web/webgpu",
      "@huggingface/transformers",
      "react",
      "react-dom",
      "react-dom/client",
      "react/jsx-runtime",
      "react/jsx-dev-runtime",
    ],
  },
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: true,
    headers: {
      "Cross-Origin-Opener-Policy": "same-origin",
      "Cross-Origin-Embedder-Policy": "credentialless",
    },
  },
  build: {
    sourcemap: false,
    chunkSizeWarningLimit: 900,
    rollupOptions: {
      /** The startup splash is its own page, so it loads without the app's bundle. */
      input: {
        main: path.resolve(__dirname, "index.html"),
        splash: path.resolve(__dirname, "splash.html"),
      },
      output: {
        manualChunks(id: string) {
          if (!id.includes("node_modules")) return;
          if (/[\\/]node_modules[\\/](react|react-dom|scheduler)[\\/]/.test(id))
            return "react";
          if (/framer-motion|motion-dom|motion-utils/.test(id)) return "motion";
          if (/onnxruntime|@huggingface/.test(id)) return "speech";
          if (
            /react-markdown|remark-|rehype-|micromark|mdast|hast|unist|katex|character-entities|property-information|space-separated-tokens|comma-separated-tokens|parse-entities/.test(
              id,
            )
          )
            return "markdown";
        },
      },
    },
  },
});
