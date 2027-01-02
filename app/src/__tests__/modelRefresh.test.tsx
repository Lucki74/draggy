// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import App from "../App";
import { SETTINGS_KEY, flushSessionSaves } from "../storage";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

afterEach(async () => {
  cleanup();
  await flushSessionSaves();
  clearFakeDraggyApi();
  localStorage.clear();
});

describe("models added to a server", () => {
  it("are asked for when the app opens and with each new chat, and nothing waits for the answer", async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    installFakeDraggyApi();
    const refresh = vi.fn(() => new Promise<void>(() => {}));
    Object.assign(window.draggy!.providers!, { refresh });
    render(<App />);
    const newChat = (await screen.findAllByRole("button", { name: /^New chat/ }))[0];
    expect(refresh).toHaveBeenCalledTimes(1);
    fireEvent.click(newChat);
    await waitFor(() => expect(refresh).toHaveBeenCalledTimes(2));
    expect(screen.getByRole("textbox")).toBeTruthy();
  });
});
