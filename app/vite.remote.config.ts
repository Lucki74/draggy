import path from "node:path";
import { gzipSync } from "node:zlib";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import type { PluginOption } from "vite";
import { pageScript } from "./scripts/pageScriptPlugin.ts";

/** Everything is one module the PC sends over the encrypted link, so styles go in with the code. */
function oneFile(fileName: string): PluginOption {
  return {
    name: "remote-one-file",
    enforce: "post",
    generateBundle(_, bundle) {
      let styles = "";
      let code = "";
      for (const [name, output] of Object.entries(bundle)) {
        if (output.type === "chunk") code += output.code;
        else if (name.endsWith(".css")) styles += String(output.source);
        else this.error(`${name} was not put inside the remote interface`);
        delete bundle[name];
      }
      const style = `{const s=document.createElement("style");s.textContent=${JSON.stringify(styles)};document.head.append(s)}\n`;
      this.emitFile({ type: "asset", fileName, source: gzipSync(style + code, { level: 9 }) });
    },
  };
}

/** Browsers that open the page all read woff2, so KaTeX's older copies of each font stay out. */
function onlyWoff2(): PluginOption {
  return {
    name: "remote-only-woff2",
    enforce: "pre",
    transform(code, id) {
      if (!id.includes("katex") || !id.endsWith(".css")) return null;
      return code.replace(/,url\([^)]*\) format\("(?:woff|truetype)"\)/g, "");
    },
  };
}

const source = path.resolve("src");

export default defineConfig({
  publicDir: false,
  plugins: [onlyWoff2(), react(), pageScript(), oneFile("remote-ui.js.gz")],
  resolve: {
    dedupe: ["react", "react-dom"],
    alias: [
      // A phone opens links itself, where the app asks the system browser.
      { find: /^.*\/platform\/externalLinks$/, replacement: path.join(source, "remote/ui/links.ts") },
      // The browser draws the window here, so the title bar keeps no room for its buttons.
      { find: /^.*\/(?:windowChrome|WindowControls)$/, replacement: path.join(source, "remote/ui/noWindow.ts") },
      { find: /^.*\/colourReader$/, replacement: path.join(source, "remote/ui/noWorker.ts") },
      { find: /^.*\/logos$/, replacement: path.join(source, "remote/ui/noServerLogos.ts") },
      // Speech runs on the PC and its workers cannot live inside one module.
      { find: /^.*\/(?:SpeechActions|speech)$/, replacement: path.join(source, "remote/ui/noSpeech.ts") },
    ],
  },
  define: { "process.env.NODE_ENV": JSON.stringify("production") },
  build: {
    outDir: "dist",
    emptyOutDir: false,
    assetsInlineLimit: () => true,
    cssCodeSplit: false,
    lib: { entry: path.join(source, "remote/ui/main.tsx"), formats: ["es"], fileName: "remote-ui" },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
});
