// @vitest-environment jsdom
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import TerminalPane from "../terminal/TerminalPane";
import { createDefaultDockLayout, terminalIdOf } from "../app/dockLayout";
import { useShellTabs } from "../terminal/useShellTabs";
import { allSessions, closeSession, resetSessions, sessionLabels, shellName } from "../terminal/terminalSessions";
import { agentBlocks, appendAgentBlock, finishAgentBlock, requestPrefill, resetTerminalBus, startAgentBlock } from "../terminal/terminalBus";
import { translations } from "../translations";
import { setUiLanguage } from "../i18n";

/** Each shell is a dock tab. Opening one starts it in the project, a code block's command lands on a
 * prompt without running, and the agent's commands show read-only. */

let language = "en";
const t = (key: string) => translations[language][key] || key;

const views: Array<{ write: ReturnType<typeof vi.fn>; focus: ReturnType<typeof vi.fn> }> = [];

vi.mock("../terminal/xtermView", () => ({
  createTerminalView: vi.fn(async () => {
    const view = {
      write: vi.fn(),
      focus: vi.fn(),
      fit: () => ({ cols: 90, rows: 25 }),
      size: () => ({ cols: 90, rows: 25 }),
      selection: () => "",
      cursorLine: () => "",
      dispose: vi.fn(),
    };
    views.push(view);
    return view;
  }),
}));

let data: (event: { id: string; data: string }) => void = () => {};
let exit: (event: { id: string; exitCode: number }) => void = () => {};
let shell: Record<string, ReturnType<typeof vi.fn>>;
let counter = 0;

beforeEach(() => {
  views.length = 0;
  counter = 0;
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  shell = {
    open: vi.fn(async (_workspace: string, options: { shell?: string }) => ({
      success: true,
      id: `pty-${++counter}`,
      shell: options.shell ?? "bash",
    })),
    write: vi.fn(async () => true),
    resize: vi.fn(async () => true),
    close: vi.fn(async () => true),
    onData: vi.fn((cb) => {
      data = cb;
      return () => {};
    }),
    onExit: vi.fn((cb) => {
      exit = cb;
      return () => {};
    }),
  };
  (window as unknown as { draggy: unknown }).draggy = { shell };
});

afterEach(() => {
  cleanup();
  resetSessions();
  resetTerminalBus();
  language = "en";
  setUiLanguage("en");
  vi.unstubAllGlobals();
});

let messages: string[] = [];

/** The app's side of the tabs: a layout that gains a tab per shell, and the pane each tab shows. */
function Harness({ savedShell = "auto" }: { savedShell?: string }) {
  const [layout, setLayout] = useState(createDefaultDockLayout());
  const [defaultShell, setDefaultShell] = useState(savedShell);
  const tabs = useShellTabs({
    workspaceId: "w1",
    defaultShell: defaultShell || undefined,
    layout,
    onLayoutChange: setLayout,
    onMessage: (text) => messages.push(text),
    onDefaultShellGone: () => setDefaultShell(""),
    t,
  });
  return (
    <div>
      <button onClick={() => void tabs.openShell()}>new shell</button>
      <button onClick={tabs.showTerminal}>show terminal</button>
      <ul>
        {layout.panes.map((pane) => (
          <li key={pane} data-testid="tab">
            {sessionLabels("w1").get(terminalIdOf(pane) ?? "")}
            <TerminalPane sessionId={terminalIdOf(pane) ?? ""} t={t} />
          </li>
        ))}
      </ul>
    </div>
  );
}

describe("the agent's commands", () => {
  const listed = () => agentBlocks().map((block) => block.id);

  it("keep a running one in the list however many follow, and drop the oldest that ended", () => {
    const run = (id: string) => startAgentBlock({ id, command: id });
    run("server");
    for (let at = 1; at <= 25; at += 1) {
      run(`c${at}`);
      finishAgentBlock(`c${at}`, { status: "done", exitCode: 0 });
    }
    expect(listed()).toEqual(["server", ...Array.from({ length: 19 }, (_, at) => `c${at + 7}`)]);

    finishAgentBlock("server", { status: "stopped" });
    run("last");
    expect(listed()).toHaveLength(20);
    expect(listed()).not.toContain("server");
  });
});

describe("shell tabs", () => {
  beforeEach(() => {
    messages = [];
  });

  it("opens a shell in the workspace as one named tab and sends the fitted size", async () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("show terminal"));

    await waitFor(() => expect(shell.open).toHaveBeenCalledWith("w1", { shell: undefined, defaultShell: undefined }));
    await waitFor(() => expect(shell.resize).toHaveBeenCalledWith("pty-1", 90, 25));
    expect(screen.getAllByTestId("tab")).toHaveLength(1);
    expect(screen.getByText("Bash")).toBeTruthy();
  });

  it("brings the open shell forward instead of starting another", async () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("show terminal"));
    await waitFor(() => expect(screen.getAllByTestId("tab")).toHaveLength(1));

    fireEvent.click(screen.getByText("show terminal"));
    expect(shell.open).toHaveBeenCalledTimes(1);
    expect(screen.getAllByTestId("tab")).toHaveLength(1);
  });

  it("numbers a second shell of the same kind", async () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(screen.getAllByTestId("tab")).toHaveLength(1));
    fireEvent.click(screen.getByText("new shell"));

    expect(await screen.findByText("Bash 2")).toBeTruthy();
  });

  it("names PowerShell and pwsh the same", () => {
    expect(shellName("powershell")).toBe("Pwsh");
    expect(shellName("pwsh.exe")).toBe("Pwsh");
    expect(shellName("cmd")).toBe("CMD");
    expect(shellName("zsh")).toBe("Zsh");
  });

  it("shows output and keeps the shell until it is closed", async () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(views).toHaveLength(1));

    act(() => data({ id: "pty-1", data: "hello" }));
    expect(views[0].write).toHaveBeenCalledWith("hello");

    act(() => closeSession("pty-1"));
    expect(shell.close).toHaveBeenCalledWith("pty-1");
  });

  it("shows what a shell printed before its id was known", async () => {
    shell.open = vi.fn(async () => {
      data({ id: "pty-1", data: "Welcome\r\n" });
      data({ id: "pty-other", data: "not ours" });
      data({ id: "pty-1", data: "$ " });
      return { success: true, id: "pty-1", shell: "bash" };
    });
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(views).toHaveLength(1));

    await waitFor(() => expect(views[0].write.mock.calls).toEqual([["Welcome\r\n"], ["$ "]]));
  });

  it("starts a shell only once its output can be heard", async () => {
    let heard = () => {};
    const ready = new Promise<void>((resolve) => (heard = resolve));
    shell.onData = vi.fn((cb) => {
      data = cb;
      return Object.assign(() => {}, { ready });
    });
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(shell.onData).toHaveBeenCalled());
    await act(async () => {});
    expect(shell.open).not.toHaveBeenCalled();

    await act(async () => heard());
    await waitFor(() => expect(shell.open).toHaveBeenCalledTimes(1));
  });

  it("knows a shell that ended before its id was known, and shows why", async () => {
    shell.open = vi.fn(async () => {
      data({ id: "pty-1", data: "no such profile" });
      exit({ id: "pty-1", exitCode: 1 });
      return { success: true, id: "pty-1", shell: "bash" };
    });
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(views).toHaveLength(1));

    expect(allSessions()[0]).toMatchObject({ exited: true, exitCode: 1 });
    await waitFor(() => expect(views[0].write.mock.calls).toEqual([["no such profile"], ["\r\n[exit 1]\r\n"]]));
  });

  it("goes on listening for a shell that is starting while the last one closes", async () => {
    const stop = vi.fn();
    shell.onData = vi.fn((cb) => {
      data = cb;
      return stop;
    });
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(views).toHaveLength(1));
    let answer: (value: unknown) => void = () => {};
    shell.open = vi.fn(() => new Promise((resolve) => (answer = resolve)));
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(shell.open).toHaveBeenCalled());

    act(() => closeSession("pty-1"));
    expect(stop).not.toHaveBeenCalled();
    await act(async () => answer({ success: true, id: "pty-2", shell: "bash" }));
    act(() => closeSession("pty-2"));
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("stops listening when the only shell cannot start", async () => {
    const stop = vi.fn();
    shell.onData = vi.fn(() => stop);
    shell.open = vi.fn(async () => ({ success: false, error: "no shell" }));
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));

    await waitFor(() => expect(messages).toHaveLength(1));
    expect(stop).toHaveBeenCalledTimes(1);
  });

  it("moves between Shell and Tasks with the arrow keys and stays on the tabs", async () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(views).toHaveLength(1));
    const tab = (name: string) => screen.getByRole("tab", { name });
    await waitFor(() => expect(views[0].focus).toHaveBeenCalled());
    views[0].focus.mockClear();

    act(() => tab("Shell").focus());
    fireEvent.keyDown(tab("Shell"), { key: "ArrowRight" });
    expect(tab("Tasks").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(tab("Tasks"));
    expect([tab("Shell").tabIndex, tab("Tasks").tabIndex]).toEqual([-1, 0]);

    fireEvent.keyDown(tab("Tasks"), { key: "ArrowLeft" });
    expect(tab("Shell").getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(tab("Shell"));
    expect(views[0].focus).not.toHaveBeenCalled();

    fireEvent.click(tab("Tasks"));
    fireEvent.click(tab("Shell"));
    expect(views[0].focus).toHaveBeenCalled();
  });

  it("marks a shell that ended so its tab can say so", async () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(views).toHaveLength(1));

    act(() => exit({ id: "pty-1", exitCode: 3 }));
    expect(allSessions()[0]).toMatchObject({ exited: true, exitCode: 3 });
  });

  it("says so when the terminal is not available", async () => {
    (window as unknown as { draggy: unknown }).draggy = {
      shell: { ...shell, open: vi.fn(async () => ({ success: false, unavailable: true })) },
    };
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));

    await waitFor(() => expect(messages).toContain(translations.en.terminalUnavailable));
    expect(screen.queryAllByTestId("tab")).toHaveLength(0);
  });

  it("sets a Default shell that is not installed back to Automatic and says so once", async () => {
    shell.open = vi.fn(async (_workspace: string, options: { defaultShell?: string }) => ({
      success: true,
      id: `pty-${++counter}`,
      shell: "powershell",
      notice: options.defaultShell ? "bash is not installed, so commands run in PowerShell instead." : undefined,
    }));
    render(<Harness savedShell="bash" />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(screen.getAllByTestId("tab")).toHaveLength(1));
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(screen.getAllByTestId("tab")).toHaveLength(2));

    expect(shell.open).toHaveBeenLastCalledWith("w1", { shell: undefined, defaultShell: undefined });
    expect(messages).toEqual(["Bash is not installed, so the terminal opened Pwsh. Default shell is now Automatic."]);
  });

  it("says a Default shell is not installed once when new shell is double-clicked", async () => {
    shell.open = vi.fn(async () => ({ success: true, id: `pty-${++counter}`, shell: "powershell" }));
    render(<Harness savedShell="bash" />);
    fireEvent.click(screen.getByText("new shell"));
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(screen.getAllByTestId("tab")).toHaveLength(2));

    expect(shell.open).toHaveBeenLastCalledWith("w1", { shell: undefined, defaultShell: undefined });
    expect(messages).toEqual(["Bash is not installed, so the terminal opened Pwsh. Default shell is now Automatic."]);
  });

  it("puts a command on the prompt without pressing Enter", async () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(views).toHaveLength(1));

    act(() => requestPrefill({ command: "npm test\n", shell: "bash" }));
    await waitFor(() => expect(shell.write).toHaveBeenCalledWith("pty-1", "npm test"));
    expect(shell.write.mock.calls.every(([, text]) => !String(text).includes("\r"))).toBe(true);
  });

  it("sends a multi-line command as a paste", async () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(views).toHaveLength(1));

    act(() => requestPrefill({ command: "echo a\necho b", shell: "bash" }));
    await waitFor(() => expect(shell.write).toHaveBeenCalledWith("pty-1", "\u001b[200~echo a\necho b\u001b[201~"));
  });

  it("starts a shell of the right kind for a command when none matches", async () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(views).toHaveLength(1));

    act(() => requestPrefill({ command: "Get-Date", shell: "pwsh" }));
    await waitFor(() => expect(shell.open).toHaveBeenCalledWith("w1", { shell: "pwsh", defaultShell: undefined }));
    await waitFor(() => expect(shell.write).toHaveBeenCalledWith("pty-2", "Get-Date"));
  });

  it("shows the agent's commands as read-only blocks", async () => {
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(views).toHaveLength(1));
    act(() => startAgentBlock({ id: "r1", command: "git status", shell: "bash" }));
    act(() => appendAgentBlock("r1", "clean"));
    act(() => finishAgentBlock("r1", { status: "done", exitCode: 0 }));

    expect(await screen.findByText("git status")).toBeTruthy();
    expect(screen.getByText("clean")).toBeTruthy();
    expect(screen.getByText("done")).toBeTruthy();
    expect(screen.getByText("git status").closest("[data-status]")?.querySelector("textarea,input")).toBeNull();
  });

  it.each([
    ["en", "[exit 1]", ["done", "failed", "stopped", "moved to the background", "failed · exit 2"]],
    ["fr", "[code de sortie 1]", ["terminée", "échouée", "arrêtée", "passée en arrière-plan", "échouée · code de sortie 2"]],
    ["es", "[código de salida 1]", ["terminado", "fallido", "detenido", "pasado a segundo plano", "fallido · código de salida 2"]],
    ["ru", "[код выхода 1]", ["готово", "ошибка", "остановлено", "перенесено в фон", "ошибка · код выхода 2"]],
  ])("says how a shell and the agent's commands ended in %s, and leaves what they printed", async (code, shellEnd, ends) => {
    language = code;
    setUiLanguage(code);
    render(<Harness />);
    fireEvent.click(screen.getByText("new shell"));
    await waitFor(() => expect(views).toHaveLength(1));
    act(() => {
      (["done", "failed", "stopped", "background"] as const).forEach((status) => {
        startAgentBlock({ id: status, command: `run ${status}` });
        finishAgentBlock(status, { status });
      });
      startAgentBlock({ id: "code", command: "npm test" });
      appendAgentBlock("code", "failed [exit 1]");
      finishAgentBlock("code", { status: "failed", exitCode: 2 });
    });
    expect([...document.querySelectorAll(".terminal-agent-status")].map((status) => status.textContent)).toEqual(ends);
    expect(screen.getByText("failed [exit 1]")).toBeTruthy();

    act(() => {
      data({ id: "pty-1", data: "stopped" });
      exit({ id: "pty-1", exitCode: 1 });
    });
    await waitFor(() => expect(views[0].write.mock.calls).toEqual([["stopped"], [`\r\n${shellEnd}\r\n`]]));
  });
});
