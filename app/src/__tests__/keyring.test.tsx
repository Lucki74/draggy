// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { KeyringGroup, KeyringNotice } from "../settings/Keyring";
import { onProvidersChange } from "../providers/useProviders";
import { translations } from "../translations";
import type { KeyringStatus } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** The key to the saved keys in the system's keyring: what is said when it cannot be had, and the way back. */

const en = (key: string) => translations.en[key];
const FINE: KeyringStatus = { wanted: true, inKeyring: true, locked: null, notMoved: null };

function install(status: KeyringStatus | null, after: KeyringStatus | null = FINE) {
  installFakeDraggyApi();
  const keyring = {
    status: vi.fn(async () => status),
    unlock: vi.fn(async () => after),
    use: vi.fn(async () => after),
  };
  (window.draggy as unknown as Record<string, unknown>).keyring = keyring;
  return keyring;
}

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

describe("the notice about the saved keys", () => {
  it("offers to unlock a locked keyring, then goes away and has the providers listed again", async () => {
    const keyring = install({ ...FINE, locked: "locked" });
    const listed = vi.fn();
    const stop = onProvidersChange(listed);
    render(<KeyringNotice t={en} />);

    expect((await screen.findByRole("status")).textContent).toContain(en("keyringLocked"));
    fireEvent.click(screen.getByRole("button", { name: en("keyringUnlock") }));

    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    expect(keyring.unlock).toHaveBeenCalledTimes(1);
    expect(listed).toHaveBeenCalled();
    stop();
  });

  it("goes away when the keys were opened for something else", async () => {
    const keyring = install({ ...FINE, locked: "locked" });
    let opened = () => {};
    Object.assign(keyring, { onOpened: (callback: () => void) => ((opened = callback), () => {}) });
    const listed = vi.fn();
    const stop = onProvidersChange(listed);
    render(<KeyringNotice t={en} />);
    await screen.findByRole("status");

    keyring.status.mockResolvedValue(FINE);
    opened();

    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    expect(listed).toHaveBeenCalled();
    stop();
  });

  it("stays when the user did not unlock it", async () => {
    const locked: KeyringStatus = { ...FINE, locked: "locked" };
    install(locked, locked);
    render(<KeyringNotice t={en} />);

    const unlock = await screen.findByRole<HTMLButtonElement>("button", { name: en("keyringUnlock") });
    fireEvent.click(unlock);

    await waitFor(() => expect(unlock.disabled).toBe(false));
    expect(screen.getByRole("status").textContent).toContain(en("keyringLocked"));
  });

  it("tells a keyring without the key from one that does not answer", async () => {
    install({ ...FINE, locked: "missing" });
    const first = render(<KeyringNotice t={en} />);
    expect((await screen.findByRole("status")).textContent).toContain(en("keyringMissing"));
    first.unmount();

    install({ ...FINE, locked: "unreachable" });
    render(<KeyringNotice t={en} />);
    expect((await screen.findByRole("status")).textContent).toContain(en("keyringUnreachable"));
  });

  it("says nothing when the keys are open", async () => {
    const keyring = install(FINE);
    render(<KeyringNotice t={en} />);

    await waitFor(() => expect(keyring.status).toHaveBeenCalled());
    expect(screen.queryByRole("status")).toBeNull();
  });
});

describe("the keyring switch in Settings", () => {
  it("writes the key to the file again when switched off", async () => {
    const keyring = install(FINE, { ...FINE, wanted: false, inKeyring: false });
    render(<KeyringGroup t={en} />);

    const toggle = await screen.findByRole("switch");
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    fireEvent.click(toggle);

    await waitFor(() => expect(toggle.getAttribute("aria-checked")).toBe("false"));
    expect(keyring.use).toHaveBeenCalledWith(false);
  });

  it("says when the key is still in the file", async () => {
    install({ wanted: true, inKeyring: false, locked: null, notMoved: "unreachable" });
    render(<KeyringGroup t={en} />);

    expect((await screen.findByRole("status")).textContent).toBe(en("keyringNotMoved"));
  });

  it("is not there where Draggy uses no keyring", async () => {
    const keyring = install(null);
    const { container } = render(<KeyringGroup t={en} />);

    await waitFor(() => expect(keyring.status).toHaveBeenCalled());
    expect(container.textContent).toBe("");
  });
});
