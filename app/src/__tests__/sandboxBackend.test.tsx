// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import SandboxBackendRows from "../settings/SandboxBackendRows";
import { translations } from "../translations";
import type { SandboxBackendChoice, SandboxBackendInfo } from "../types";

/** Where commands run: the Settings rows that pick Draggy's sandbox, Docker or an SSH host. The Docker image
 * downloads only after a yes, and a choice goes to the main process as it is. */

const en = (key: string) => translations.en[key];
const PINNED = "debian:bookworm-slim@sha256:pinned";

function fakeBackend(choice: SandboxBackendChoice, docker: Partial<SandboxBackendInfo["docker"]> = {}, sshHosts: string[] = []) {
  const state: SandboxBackendInfo = {
    choice,
    docker: { installed: true, ready: true, problem: null, image: PINNED, pinned: PINNED, ...docker },
    sshHosts,
  };
  const calls: unknown[] = [];
  const api = {
    status: vi.fn(async () => ({ state: "ready" })),
    backend: vi.fn(async () => structuredClone(state)),
    setBackend: vi.fn(async (next: SandboxBackendChoice) => {
      calls.push(["setBackend", next]);
      state.choice = next;
      return { success: true };
    }),
    pullDocker: vi.fn(async () => {
      calls.push(["pullDocker"]);
      state.docker.ready = true;
      state.docker.problem = null;
      return { success: true };
    }),
  };
  vi.stubGlobal("draggy", { sandbox: api });
  return { api, calls };
}

async function renderRows() {
  await act(async () => {
    render(<SandboxBackendRows t={en} />);
  });
}

async function pick(label: string, option: string) {
  fireEvent.click(screen.getByRole("combobox", { name: label }));
  await act(async () => {
    fireEvent.click(within(screen.getByRole("listbox", { name: label })).getByRole("option", { name: option }));
  });
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("where commands run", () => {
  it("shows nothing where the main process cannot answer", async () => {
    vi.stubGlobal("draggy", { sandbox: {} });
    await renderRows();
    expect(document.body.textContent).toBe("");
  });

  it("saves Docker as the backend", async () => {
    const { calls } = fakeBackend({ backend: "vm" });
    await renderRows();
    await pick(en("sandboxBackend"), en("sandboxBackendDocker"));
    expect(calls).toEqual([["setBackend", { backend: "docker" }]]);
    expect(screen.getByText(en("sandboxDockerReady"))).toBeTruthy();
  });

  it("downloads the Docker image only after a yes", async () => {
    const { calls } = fakeBackend({ backend: "docker" }, { ready: false, problem: "The image is not downloaded yet." });
    await renderRows();
    fireEvent.click(screen.getByRole("button", { name: en("sandboxDockerPull") }));
    const dialog = screen.getByRole("dialog");
    expect(calls).toEqual([]);
    await act(async () => {
      fireEvent.click(within(dialog).getByRole("button", { name: en("sandboxConfirmDownload") }));
    });
    expect(calls).toEqual([["pullDocker"]]);
    expect(screen.getByText(en("sandboxDockerReady"))).toBeTruthy();
  });

  it("offers no download where Docker is missing", async () => {
    fakeBackend({ backend: "docker" }, { installed: false, ready: false });
    await renderRows();
    expect(screen.getByText(en("sandboxDockerMissing"))).toBeTruthy();
    expect(screen.queryByRole("button", { name: en("sandboxDockerPull") })).toBeNull();
  });

  it("picks an SSH host from ~/.ssh/config", async () => {
    const { calls } = fakeBackend({ backend: "ssh" }, {}, ["build-box", "gpu"]);
    await renderRows();
    await pick(en("sandboxSshHost"), "gpu");
    expect(calls).toEqual([["setBackend", { backend: "ssh", sshHost: "gpu" }]]);
  });

  it("says when ~/.ssh/config names no host", async () => {
    fakeBackend({ backend: "ssh" });
    await renderRows();
    expect(screen.getByText(en("sandboxSshNoHosts"))).toBeTruthy();
  });
});
