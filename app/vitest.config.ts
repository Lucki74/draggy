import { defineConfig } from "vitest/config";
import { settingsRows } from "./scripts/settingsRowsPlugin.ts";

// These fail in a Node VM context, which lacks some globals, has its own Float32Array and locks `window`.
// The denoise tests only run about five times slower there, close to the timeout.
const isolatedTests = [
  "src/__tests__/coreSetup.test.ts",
  "src/__tests__/denoise.test.ts",
  "src/__tests__/extensions.test.tsx",
  "src/__tests__/hooksPage.test.tsx",
  "src/__tests__/importTab.test.tsx",
  "src/__tests__/liveContext.test.ts",
  "src/__tests__/projectHooks.test.ts",
  "src/__tests__/remoteClientConfirm.test.ts",
  "src/__tests__/replyLoadsNothing.test.tsx",
  "src/__tests__/researchFollowUp.test.tsx",
  "src/__tests__/retry.test.ts",
  "src/__tests__/speech.test.ts",
];

export default defineConfig({
  plugins: [settingsRows()],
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
