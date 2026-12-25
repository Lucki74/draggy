// @vitest-environment jsdom
import { act } from "@testing-library/react";
import { motion } from "framer-motion";
import { afterEach, expect, it, vi } from "vitest";

/** The whole app follows the system's reduced motion setting, whatever a component animates. */

vi.mock("../platform/bridge", () => ({}));
vi.mock("../App.tsx", () => ({ default: () => <motion.p initial={{ x: 200 }} animate={{ x: 0 }} transition={{ duration: 60 }} /> }));

afterEach(() => {
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  vi.resetModules();
});

async function startApp(reduced: boolean) {
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: reduced && query.includes("reduced-motion"), addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }));
  document.body.innerHTML = '<div id="root"></div>';
  await act(async () => void (await import("../main")));
  await act(() => new Promise((resolve) => setTimeout(resolve, 100)));
  return document.querySelector("p")!.style.transform;
}

it("puts things in place at once with reduced motion on", async () => {
  expect(await startApp(true)).toBe("none");
});
