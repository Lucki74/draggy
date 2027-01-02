// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import App from "../App";
import { LAST_PROJECT_KEY, MODE_KEY } from "../app/modes";
import { ACTIVE_WORKSPACE_KEY } from "../app/useWorkspaces";
import { SETTINGS_KEY, flushSessionSaves } from "../storage";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

/** The list of projects comes from the database a moment after the window. What is pressed meanwhile counts for the project that was open. */

const text = translations.en;
const place = { name: "", settings: {}, grants: [], permissionMode: "auto", createdAt: 0, updatedAt: 0 };
const chats = { ...place, id: "default", kind: "chat", rootPath: null };
const oats = { ...place, id: "oats", name: "oat-prices", kind: "project", rootPath: "/projects/oats" };
const bikes = { ...place, id: "bikes", name: "bike-counts", kind: "project", rootPath: "/projects/bikes" };

let listArrives: (workspaces: unknown[]) => Promise<void>;

beforeEach(async () => {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
  localStorage.setItem(MODE_KEY, "code");
  localStorage.setItem(ACTIVE_WORKSPACE_KEY, "bikes");
  localStorage.setItem(LAST_PROJECT_KEY, "bikes");
  installFakeDraggyApi();
  const list = new Promise((resolve) => {
    listArrives = (workspaces) => act(async () => resolve({ success: true, workspaces }));
  });
  window.draggy!.workspaces.list = (() => list) as never;
  render(<App />);
  await screen.findByRole("radio", { name: "Code" }, FIRST_LOAD);
});

afterEach(async () => {
  cleanup();
  await flushSessionSaves();
  clearFakeDraggyApi();
  localStorage.clear();
});

const press = (key: string) => act(async () => void fireEvent.keyDown(window, { key, ctrlKey: true, shiftKey: true }));
const filesPane = () => screen.queryByRole("button", { name: `${text.closePane} ${text.projectFiles}` });
const startPage = () => screen.queryByRole("heading", { name: text.codeHomeTitle });

describe("before the project list is there", () => {
  it("Files opens beside the project", async () => {
    await press("F");
    await listArrives([chats, oats, bikes]);
    expect(filesPane()).toBeTruthy();
  });

  it("Chat and back to Code lands in the project that was open", async () => {
    await press("X");
    await press("X");
    await listArrives([chats, oats, bikes]);
    expect(startPage()).toBeNull();
    expect(localStorage.getItem(ACTIVE_WORKSPACE_KEY)).toBe("bikes");
  });

  it("a project that is gone gives way to the start page", async () => {
    await press("X");
    await press("X");
    await listArrives([chats]);
    expect(startPage()).toBeTruthy();
    expect(localStorage.getItem(ACTIVE_WORKSPACE_KEY)).toBe("default");
    await press("F");
    expect(filesPane()).toBeNull();
  });
});

describe("once the project list is there", () => {
  it("Chat and back to Code does not open a project that was removed", async () => {
    localStorage.setItem(ACTIVE_WORKSPACE_KEY, "default");
    await listArrives([chats]);
    await press("X");
    await press("X");
    expect(startPage()).toBeTruthy();
    expect(localStorage.getItem(ACTIVE_WORKSPACE_KEY)).toBe("default");
  });
});
