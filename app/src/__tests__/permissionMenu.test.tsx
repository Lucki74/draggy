// @vitest-environment jsdom
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import PermissionPicker from "../chat/PermissionPicker";
import { permissionModes } from "../app/modes";
import { refreshRiskModel, smartState, type RiskModelState } from "../app/riskModel";
import { refreshSandbox } from "../app/sandbox";
import { translations } from "../translations";
import type { PermissionMode, SandboxStatus } from "../types";

const t = (key: string) => translations.en[key] || key;

function Picker({ onPick, start = "ask" }: { onPick: (mode: PermissionMode) => void; start?: PermissionMode }) {
  const [open, setOpen] = useState(false);
  return <PermissionPicker mode={start} open={open} onOpenChange={setOpen} onPick={onPick} onEnableTools={vi.fn()} commandsOutside={false} t={t} />;
}

const trigger = () => screen.getByRole("button", { name: /^Permissions/ });
/** The sentence under the rows. The others lie under it unseen, to keep the height. */
const told = () => [...screen.getByRole("menu").querySelectorAll("p")].filter((line) => !line.classList.contains("invisible")).map((line) => line.textContent);

afterEach(cleanup);

describe("the permission menu", () => {
  it("opens on the mode in use and names every row with its whole sentence", () => {
    render(<Picker onPick={vi.fn()} />);
    fireEvent.click(trigger());

    const rows = screen.getAllByRole("menuitemradio");
    expect(rows.map((row) => row.getAttribute("aria-checked"))).toEqual(["false", "true", "false", "false", "false"]);
    expect(document.activeElement).toBe(rows[1]);
    for (const { label, hint } of permissionModes(false)) expect(screen.getByRole("menuitemradio", { name: `${t(label)} ${t(hint)}` })).toBeTruthy();
  });

  it("tells about the row the keys or the pointer are on", () => {
    render(<Picker onPick={vi.fn()} />);
    fireEvent.click(trigger());
    const hints = permissionModes(false).map((mode) => t(mode.hint));

    expect(told()).toEqual([hints[1]]);
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(told()).toEqual([hints[2]]);
    fireEvent.mouseEnter(screen.getByRole("menuitemradio", { name: /^YOLO/ }));
    expect(told()).toEqual([hints[4]]);
  });

  it("still asks before YOLO, by click and by digit", () => {
    const onPick = vi.fn();
    render(<Picker onPick={onPick} />);
    fireEvent.click(trigger());
    fireEvent.click(screen.getByRole("menuitemradio", { name: /^YOLO/ }));
    expect(onPick).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));

    fireEvent.click(trigger());
    fireEvent.keyDown(document.activeElement!, { key: "5" });
    expect(onPick).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "YOLO" }));
    expect(onPick).toHaveBeenCalledExactlyOnceWith("auto");
  });

  it("puts the YOLO question on the page itself, where the sidebar cannot cover it", () => {
    const { container } = render(<Picker onPick={vi.fn()} />);
    fireEvent.click(trigger());
    fireEvent.click(screen.getByRole("menuitemradio", { name: /^YOLO/ }));
    expect(container.contains(screen.getByRole("dialog"))).toBe(false);
  });

  it("finds its place again when the window changes size", () => {
    render(<Picker onPick={vi.fn()} />);
    fireEvent.click(trigger());
    const height = window.innerHeight;
    const highest = screen.getByRole("menu").style.maxHeight;
    window.innerHeight = height - 200;
    fireEvent(window, new Event("resize"));
    window.innerHeight = height;
    expect(parseFloat(screen.getByRole("menu").style.maxHeight)).toBe(parseFloat(highest) - 200);
  });

  it("closes on Escape and on a press beside it, and Escape gives the shield its focus back", () => {
    render(<Picker onPick={vi.fn()} />);
    fireEvent.click(trigger());
    fireEvent.pointerDown(screen.getAllByRole("menuitemradio")[0]);
    expect(screen.getByRole("menu")).toBeTruthy();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(trigger());

    fireEvent.click(trigger());
    fireEvent.pointerDown(document.body);
    expect(screen.queryByRole("menu")).toBeNull();
  });
});

describe("Smart in the menu", () => {
  const install = vi.fn();
  let installed = false;
  let sandbox: SandboxStatus = { state: "ready" };

  async function computer(now: { installed: boolean; sandbox?: SandboxStatus }) {
    installed = now.installed;
    sandbox = now.sandbox ?? { state: "ready" };
    (window as unknown as { draggy: unknown }).draggy = {
      sandbox: { status: async () => sandbox },
      risk: {
        status: async () => ({ supported: true, installed, loaded: false, model: "LANCET Nano 0.6.0", size: 171_621_355 }),
        install,
        onProgress: () => () => {},
      },
    };
    await act(async () => {
      await refreshSandbox();
      await refreshRiskModel();
    });
  }

  afterEach(() => {
    install.mockReset();
    delete (window as unknown as { draggy?: unknown }).draggy;
  });

  const smart = () => screen.getByRole("menuitemradio", { name: /^Smart/ });

  it("offers no Accept edits, and shows one still saved as Smart", () => {
    const onPick = vi.fn();
    render(<Picker onPick={onPick} start="acceptEdits" />);
    expect(trigger().getAttribute("aria-label")).toContain("Smart");
    fireEvent.click(trigger());
    const names = ["Plan only", "Ask first", "Smart", "Turbo", "YOLO"];
    expect(screen.getAllByRole("menuitemradio").map((row, at) => row.textContent?.startsWith(names[at]))).toEqual(names.map(() => true));
    expect(smart().getAttribute("aria-checked")).toBe("true");
  });

  it("asks before the download, and Cancel leaves the mode as it was", async () => {
    await computer({ installed: false });
    const onPick = vi.fn();
    render(<Picker onPick={onPick} />);
    fireEvent.click(trigger());
    fireEvent.click(smart());
    expect(screen.getByRole("dialog").textContent).toContain("LANCET Nano 0.6.0 and ONNX Runtime, 172 MB in all.");
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onPick).not.toHaveBeenCalled();
    expect(install).not.toHaveBeenCalled();
  });

  it("switches at once after a yes, says the model is on its way, and offers it again after a failure", async () => {
    await computer({ installed: false });
    let settle = (_result: { success: boolean; error?: string }) => {};
    install.mockReturnValue(new Promise((resolve) => (settle = resolve)));
    const onPick = vi.fn();
    render(<Picker onPick={onPick} start="smart" />);
    fireEvent.click(trigger());
    expect(told()).toEqual([t("permissionSmartHintMissing")]);
    fireEvent.click(smart());
    fireEvent.click(screen.getByRole("button", { name: "Download" }));
    expect(onPick).toHaveBeenCalledExactlyOnceWith("smart");

    fireEvent.click(trigger());
    await waitFor(() => expect(told()).toEqual([t("permissionSmartHintLoading")]));
    await act(async () => settle({ success: false, error: "offline" }));
    await waitFor(() => expect(told()).toEqual([t("permissionSmartHintMissing")]));
    fireEvent.click(smart());
    expect(screen.getByRole("button", { name: "Download" })).toBeTruthy();
  });

  it("switches without a question once the model is here", async () => {
    await computer({ installed: true });
    const onPick = vi.fn();
    render(<Picker onPick={onPick} />);
    fireEvent.click(trigger());
    fireEvent.click(smart());
    expect(onPick).toHaveBeenCalledExactlyOnceWith("smart");
  });

  it("offers no download where no sandbox runs commands, and says what is left", async () => {
    await computer({ installed: false, sandbox: { state: "unavailable", reason: "noKvm" } as SandboxStatus });
    const onPick = vi.fn();
    render(<Picker onPick={onPick} start="smart" />);
    fireEvent.click(trigger());
    expect(told()).toEqual([t("permissionSmartHintOff")]);
    fireEvent.click(smart());
    expect(onPick).toHaveBeenCalledExactlyOnceWith("smart");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("never offers the download on a phone, where it would be for another computer", async () => {
    await computer({ installed: true });
    const onPick = vi.fn();
    render(<PermissionPicker mode="ask" open onOpenChange={vi.fn()} onPick={onPick} onEnableTools={vi.fn()} commandsOutside={false} smartThere="missing" t={t} />);
    fireEvent.click(smart());
    expect(onPick).toHaveBeenCalledExactlyOnceWith("smart");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("knows what Smart can do from the sandbox and the model", () => {
    const model = (change: Partial<NonNullable<RiskModelState["status"]>>, percent: number | null = null): RiskModelState => ({
      status: { supported: true, installed: true, loaded: false, model: "", size: 1, ...change } as RiskModelState["status"],
      percent,
      failure: null,
    });
    expect(smartState({ state: "ready" }, model({}))).toBe("ready");
    expect(smartState({ state: "loading" }, model({}))).toBe("ready");
    expect(smartState({ state: "ready" }, model({ installed: false }))).toBe("missing");
    expect(smartState({ state: "ready" }, model({ installed: false }, 40))).toBe("loading");
    expect(smartState({ state: "ready" }, model({ supported: false }))).toBe("off");
    expect(smartState({ state: "macos" }, model({}))).toBe("off");
    expect(smartState({ state: "missing", bytes: 1 } as SandboxStatus, model({}))).toBe("off");
  });
});
