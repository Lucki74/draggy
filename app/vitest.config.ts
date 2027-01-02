import { defineConfig } from "vitest/config";
import { pageScript } from "./scripts/pageScriptPlugin.ts";
import { settingsRows } from "./scripts/settingsRowsPlugin.ts";

// These replace `window`, or need the Float32Array, Error or module loader that a VM context does not share.
// The denoise tests pass in one, but take about five times as long. liveContext needs a clock that is already past
// its first 250 ms, and a VM context starts a new one for each file.
// mermaid and mermaidBars run the real library, whose colour package a VM context looks for in the wrong folder.
const isolatedTests = [
  "src/__tests__/denoise.test.ts",
  "src/__tests__/extensions.test.tsx",
  "src/__tests__/framePageStart.test.ts",
  "src/__tests__/importTab.test.tsx",
  "src/__tests__/liveContext.test.ts",
  "src/__tests__/mermaidBars.test.ts",
  "src/__tests__/mermaid.test.ts",
  "src/__tests__/replyLoadsNothing.test.tsx",
  "src/__tests__/researchFollowUp.test.tsx",
  "src/__tests__/retry.test.ts",
  "src/__tests__/speech.test.ts",
];

export default defineConfig({
  plugins: [settingsRows(), pageScript()],
  test: {
    // Component tests carry their own `@vitest-environment jsdom` docblock,
    // so the logic suite keeps running in plain Node with nothing stubbed.
    environment: "node",
    // Windows runners are slower at process starts and file I/O (the engine fixtures spawn a stub server per case).
    testTimeout: process.platform === "win32" ? 60000 : 15000,
    hookTimeout: process.platform === "win32" ? 60000 : 15000,
    setupFiles: ["src/__tests__/helpers/setup.ts"],
    reporters: ["default"],
    projects: [
      {
        extends: true,
        test: {
          name: "vm",
          pool: "vmForks",
          include: ["src/**/*.test.ts", "src/**/*.test.tsx"],
          exclude: isolatedTests,
        },
      },
      {
        extends: true,
        test: { name: "isolated", pool: "forks", include: isolatedTests },
      },
    ],
    coverage: {
      // The logic-heavy modules the suite is actually aimed at. Screens and workers are left out:
      // they are driven by the desktop app and a GPU, not by anything a coverage number here would mean.
      include: [
        "src/agent/*.ts",
        "src/chat/attachments.ts",
        "src/chat/slashCommands.ts",
        "src/tools/mcp.ts",
        "src/embedModel.ts",
        "src/fileList.ts",
        "src/greetings.ts",
        "src/modelKinds.ts",
        "src/modelRecommendations.ts",
        "src/llama.ts",
        "src/storage.ts",
        "src/toolParsing.ts",
        "src/tools/registry.ts",
        "src/utils.ts",
        "src/voice/*.ts",
        "src/vram.ts",
      ],
    },
  },
});
