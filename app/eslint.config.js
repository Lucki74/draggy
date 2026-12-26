import js from '@eslint/js'
import globals from 'globals'
import reactHooks from 'eslint-plugin-react-hooks'
import reactRefresh from 'eslint-plugin-react-refresh'
import tseslint from 'typescript-eslint'
import { defineConfig, globalIgnores } from 'eslint/config'

export default defineConfig([
  globalIgnores(['dist', 'src-tauri/target', 'src-tauri/gen', '.claude', 'scratch', 'vendor', 'src-tauri/binaries', 'dist-remote']),
  {
    files: ['**/*.{ts,tsx}'],
    extends: [
      js.configs.recommended,
      tseslint.configs.recommended,
      reactHooks.configs.flat.recommended,
      reactRefresh.configs.vite,
    ],
    languageOptions: {
      globals: globals.browser,
    },
    rules: {
      // Allow _-prefixed args kept for interface compatibility.
      '@typescript-eslint/no-unused-vars': ['error', { argsIgnorePattern: '^_', varsIgnorePattern: '^_' }],
    },
  },
  // The build scripts. Without a block of their own these are parsed and then
  // left alone: no rules run, and `require`, `process` and `__dirname` read as undefined globals.
  {
    files: ['scripts/**/*.mjs', '*.config.js'],
    extends: [js.configs.recommended],
    languageOptions: {
      globals: { ...globals.node },
    },
  },
  // The benchmark runs parts of these inside the page it opens.
  {
    files: ['scripts/ui-bench.mjs', 'scripts/ui-bench/shell.mjs'],
    languageOptions: { globals: globals.browser },
  },
])
