// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import ApprovalCard from "../chat/ApprovalCard";
import { coveredParts } from "../chat/approvalDisplay";
import { registerOverlay, wholeWindow } from "../ui/overlays";
import { translations } from "../translations";
import filesOpsJson from "../../../shared/fixtures/tools/files-ops.json";
import type { ApprovalAnswer, AskedChange, SandboxStatus, SearchStep } from "../types";

/** The card a turn parks on. Everything about it is a promise to the user: the buttons say how far
 * the permission goes, and once it is answered it stops being a question. */

// The sandbox status the card reads, set by each test.
const sandbox = vi.hoisted(() => ({ status: { state: "missing", bytes: 164_000_000 } as SandboxStatus, failure: null as string | null, mac: false }));
vi.mock("../app/sandbox", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../app/sandbox")>()),
  useSandbox: () => sandbox,
  get NO_SANDBOX() {
    return sandbox.mac;
  },
}));

const t = (key: string) => translations.en[key] || key;

const waiting: SearchStep = {
  id: "step-1",
  type: "approval",
  content: "Needs your approval",
  isComplete: false,
  approval: {
    id: "step-1",
    tool: "write_file",
    target: "C:\\projects\\thing\\notes.md",
    reason: "This changes something outside Draggy.",
  },
};

const openMore = () => fireEvent.click(screen.getByRole("button", { name: "More" }));

afterEach(() => {
  cleanup();
  sandbox.mac = false;
});

describe("a call waiting on the user", () => {
  it("shows all a call without a file or an address was given", () => {
    const approval = { ...waiting.approval!, tool: "run_subagent", target: null, given: "task: Check every link\nallow_edits: true" };
    const { rerender } = render(<ApprovalCard step={{ ...waiting, approval }} t={t} />);
    expect(screen.getByText("Start a subagent?")).toBeTruthy();
    expect(document.querySelector("pre")!.textContent).toBe("task: Check every link\nallow_edits: true");

    rerender(<ApprovalCard step={{ ...waiting, approval: { ...approval, tool: "notes__delete", target: "a.txt", given: "force: true" } }} t={t} />);
    expect(document.querySelector("pre")!.textContent).toBe("a.txt\nforce: true");

    rerender(<ApprovalCard step={{ ...waiting, approval: { ...approval, tool: "git_commit", kind: "command", allows: [], given: "message: Open every day" } }} t={t} />);
    expect(screen.getByText("Make this commit?")).toBeTruthy();
    expect(document.querySelector("pre")!.textContent).toBe("message: Open every day");
  });

  it("says what is being asked for and where", () => {
    render(<ApprovalCard step={waiting} t={t} />);

    expect(screen.getByText("Write this file?")).toBeTruthy();
    expect(screen.getByText("C:\\projects\\thing\\notes.md")).toBeTruthy();
    expect(screen.getByRole("group", { name: "Needs your approval" })).toBeTruthy();
  });

  it("offers no lasting answer for a post to somebody else's repository", () => {
    const post = { ...waiting, approval: { id: "step-1", tool: "pr_create", target: "github.com/up/lib", reason: "", allows: [] } };
    render(<ApprovalCard step={post} t={t} onAnswer={() => {}} />);

    expect(screen.getByText("github.com/up/lib")).toBeTruthy();
    expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual(["Allow once1", "Don't2"]);
  });

  it("offers this one call and no at once, and the two wider ways under More", () => {
    render(<ApprovalCard step={waiting} t={t} />);
    const buttons = () => screen.getAllByRole("button").map((button) => button.textContent);
    expect(buttons()).toEqual(["Allow once1", "Don't4", "More"]);
    openMore();
    expect(buttons()).toEqual(["Allow once1", "Don't4", "More", "Allow for this task2", "Always allow here3"]);

    for (const label of [
      "Allow once",
      "Allow for this task",
      "Always allow here",
      "Don't",
    ]) {
      expect(screen.getByRole("button", { name: label })).toBeTruthy();
    }
  });

  it("passes on how far the permission goes", () => {
    const onAnswer = vi.fn();
    render(<ApprovalCard step={waiting} t={t} onAnswer={onAnswer} />);

    openMore();
    screen.getByRole("button", { name: "Always allow here" }).click();

    expect(onAnswer).toHaveBeenCalledWith("step-1", "workspace");
  });

  it("takes the keyboard focus as soon as it appears, but not onto a button an Enter would press", () => {
    render(<ApprovalCard step={waiting} t={t} onAnswer={vi.fn()} />);

    expect(document.activeElement).toBe(screen.getByRole("group", { name: "Needs your approval" }));
  });

  it("does not steal focus if the user is actively typing in an input", () => {
    const input = document.createElement("input");
    document.body.appendChild(input);
    input.focus();
    render(<ApprovalCard step={waiting} t={t} onAnswer={vi.fn()} />);
    expect(document.activeElement).toBe(input);
    document.body.removeChild(input);
  });

  it("takes no click that may have been meant for what stood there before", () => {
    vi.useFakeTimers({ toFake: ["performance"] });
    const onAnswer = vi.fn();
    render(<ApprovalCard step={waiting} t={t} onAnswer={onAnswer} />);
    const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }), { detail: 1 });
    click("Allow once");
    expect(onAnswer).not.toHaveBeenCalled();
    vi.advanceTimersByTime(500);
    click("More");
    click("Always allow here");
    expect(onAnswer).not.toHaveBeenCalled();
    vi.advanceTimersByTime(500);
    click("Allow once");
    expect(onAnswer).toHaveBeenCalledExactlyOnceWith("step-1", "once");
    vi.useRealTimers();
  });

  it("refuses through the same handler", () => {
    const onAnswer = vi.fn();
    render(<ApprovalCard step={waiting} t={t} onAnswer={onAnswer} />);

    screen.getByRole("button", { name: "Don't" }).click();

    expect(onAnswer).toHaveBeenCalledWith("step-1", "no");
  });

  it("stops being a question once it is answered", () => {
    const answered: SearchStep = { ...waiting, answer: "once", isComplete: true };
    render(<ApprovalCard step={answered} t={t} />);

    expect(screen.queryByRole("button")).toBeNull();
    expect(screen.getByText(/Allowed/)).toBeTruthy();
  });

  it("shows a refusal as a refusal", () => {
    const refused: SearchStep = { ...waiting, answer: "no", isComplete: true };
    render(<ApprovalCard step={refused} t={t} />);

    expect(screen.getByText(/Declined/)).toBeTruthy();
  });

  it("says nothing at all without a call to ask about", () => {
    const { container } = render(
      <ApprovalCard step={{ ...waiting, approval: undefined }} t={t} />,
    );

    expect(container.firstChild).toBeNull();
  });

  it("reads in the user's language", () => {
    const french = (key: string) => translations.fr[key] || key;
    render(<ApprovalCard step={waiting} t={french} />);

    expect(screen.getByText("Écrire ce fichier ?")).toBeTruthy();
    expect(
      screen.getByRole("button", { name: "Autoriser une fois" }),
    ).toBeTruthy();
  });

  it("survives a call about nothing in particular", () => {
    const noTarget: SearchStep = {
      ...waiting,
      approval: { ...waiting.approval!, target: null },
    };
    render(<ApprovalCard step={noTarget} t={t} />);

    expect(screen.getByText("Use write_file?")).toBeTruthy();
  });
});

describe("a key that answers", () => {
  const allow = () => screen.getByRole("button", { name: "Allow once" });
  const show = () => {
    const onAnswer = vi.fn();
    render(<ApprovalCard step={waiting} t={t} onAnswer={onAnswer} />);
    return onAnswer;
  };

  afterEach(() => {
    delete (document as { elementFromPoint?: unknown }).elementFromPoint;
  });

  it("takes the number of the answer", () => {
    const onAnswer = show();
    fireEvent.keyDown(document.body, { key: "4" });
    expect(onAnswer).toHaveBeenCalledWith("step-1", "no");
  });

  it.each([["2", "task"], ["3", "workspace"]])("gives a lasting yes only while its button can be read: %s", (key, answer) => {
    const onAnswer = show();
    // Taken all the same, so it does not start a message instead.
    expect(fireEvent.keyDown(document.body, { key })).toBe(false);
    expect(onAnswer).not.toHaveBeenCalled();
    openMore();
    // The question and "Allow once" are in view, the row under More is still below the edge.
    const lasting = screen.getByRole("button", { name: key === "2" ? "Allow for this task" : /^Always allow/ });
    allow().getBoundingClientRect = () => new DOMRect(0, 100, 0, 0);
    lasting.getBoundingClientRect = () => new DOMRect(0, 900, 0, 0);
    const heading = () => screen.getByText("Write this file?");
    document.elementFromPoint = (_x, y) => (y > 800 ? document.body : y > 50 ? allow() : heading());
    fireEvent.keyDown(document.body, { key });
    expect(onAnswer).not.toHaveBeenCalled();
    lasting.getBoundingClientRect = () => new DOMRect(0, 200, 0, 0);
    document.elementFromPoint = (_x, y) => (y > 150 ? lasting : y > 50 ? allow() : heading());
    fireEvent.keyDown(document.body, { key });
    expect(onAnswer.mock.calls).toEqual([["step-1", answer]]);
  });

  it.each([["1", "once"], ["4", "no"]])("means the same with More open or closed: %s", (key, answer) => {
    const onAnswer = show();
    fireEvent.keyDown(document.body, { key });
    openMore();
    fireEvent.keyDown(document.body, { key });
    expect(onAnswer.mock.calls).toEqual([["step-1", answer], ["step-1", answer]]);
  });

  it("does nothing while a layer such as Settings, the palette or a dialog is open", () => {
    const close = registerOverlay(wholeWindow);
    const onAnswer = show();
    expect(document.activeElement).not.toBe(allow());
    for (const key of ["1", "2", "3", "4"]) fireEvent.keyDown(document.body, { key });
    allow().focus();
    // Enter on a focused button arrives as a click with no pointer behind it.
    fireEvent.click(allow(), { detail: 0 });
    expect(onAnswer).not.toHaveBeenCalled();

    close();
    fireEvent.keyDown(document.body, { key: "1" });
    expect(onAnswer).toHaveBeenCalledWith("step-1", "once");
  });

  it("does nothing while the card is scrolled away or covered", () => {
    const onAnswer = show();
    document.elementFromPoint = () => document.body;
    fireEvent.keyDown(document.body, { key: "1" });
    fireEvent.click(allow(), { detail: 0 });
    expect(onAnswer).not.toHaveBeenCalled();
  });

  it("does nothing while only the buttons are in view and not what they answer", () => {
    const onAnswer = show();
    document.elementFromPoint = () => allow();
    fireEvent.keyDown(document.body, { key: "1" });
    expect(onAnswer).not.toHaveBeenCalled();
    fireEvent.click(allow(), { detail: 0 });
    expect(onAnswer).toHaveBeenCalledWith("step-1", "once");
  });

  it("does nothing while the user types", () => {
    const onAnswer = show();
    const field = document.body.appendChild(document.createElement("textarea"));
    fireEvent.keyDown(field, { key: "1" });
    field.remove();
    expect(onAnswer).not.toHaveBeenCalled();
  });

  it("answers one card a press, however long the key is held", () => {
    const onAnswer = show();
    fireEvent.keyDown(document.body, { key: "1", repeat: true });
    expect(onAnswer).not.toHaveBeenCalled();
  });
});

describe("the answers it can give", () => {
  it("covers every one the permission engine understands", () => {
    const onAnswer = vi.fn();
    render(<ApprovalCard step={waiting} t={t} onAnswer={onAnswer} />);
    openMore();

    for (const label of [
      "Allow once",
      "Allow for this task",
      "Always allow here",
      "Don't",
    ]) {
      screen.getByRole("button", { name: label }).click();
    }

    const given = onAnswer.mock.calls.map((call) => call[1] as ApprovalAnswer);
    expect(given).toEqual(["once", "task", "workspace", "no"]);
  });
});

describe("a command waiting on the user", () => {
  const command: SearchStep = {
    ...waiting,
    approval: {
      id: "step-1",
      tool: "run_command",
      target: "npm test -- --run",
      reason: "This runs a command on the user's computer, so the user is asked first.",
      kind: "command",
      allows: ["npm test"],
    },
  };

  it("shows the command itself, and what always allowing it would remember", () => {
    render(<ApprovalCard step={command} t={t} />);

    expect(screen.getByText("Run this command?")).toBeTruthy();
    expect(screen.getByText("npm test -- --run")).toBeTruthy();
    openMore();
    expect(screen.getByRole("button", { name: "Always allow npm test" })).toBeTruthy();
  });

  it("lights the part of the command a wider answer would allow again, and only while one is pointed at", () => {
    const target = "npm install vitest && npm test -- --run";
    const { container } = render(<ApprovalCard step={{ ...command, approval: { ...command.approval!, target, allows: ["npm install", "npm test"] } }} t={t} />);
    const pre = container.querySelector("pre")!;
    const lit = () => [...pre.querySelectorAll(".bg-accent-soft")].map((part) => part.textContent);
    openMore();
    expect(lit()).toEqual([]);
    fireEvent.pointerOver(screen.getByRole("button", { name: /Always allow/ }));
    expect(lit()).toEqual(["npm install", "npm test"]);
    expect(pre.textContent).toBe(target);
    fireEvent.pointerLeave(screen.getByRole("button", { name: /Always allow/ }).parentElement!);
    expect(lit()).toEqual([]);
  });

  it("points at no part of a command when one it would allow can't be found in it", () => {
    expect(coveredParts("echo npm test && ls", ["ls"])).toEqual([[17, 19]]);
    expect(coveredParts("echo npm test", ["npm test"])).toBeNull();
    expect(coveredParts("npm tester", ["npm test"])).toBeNull();
  });

  it("says that text goes into a running task", () => {
    const typing: SearchStep = { ...command, approval: { ...command.approval!, tool: "task_input", target: "rm notes.md", allows: [] } };
    render(<ApprovalCard step={typing} t={t} />);

    expect(screen.getByText("Type this into a running task?")).toBeTruthy();
    expect(screen.queryByText("Run this command?")).toBeNull();
  });

  it("says that nothing will be typed when the model gave no text", () => {
    const typing: SearchStep = { ...command, approval: { ...command.approval!, tool: "task_input", target: null, allows: [] } };
    const { container, rerender } = render(<ApprovalCard step={typing} t={t} />);

    expect(screen.getByText(translations.en.approvalTaskInputEmpty)).toBeTruthy();
    expect(container.querySelector("pre")).toBeNull();

    rerender(<ApprovalCard step={{ ...typing, answer: "once" }} t={t} />);
    expect(container.textContent).toContain("Type into a running task");
    expect(container.textContent).not.toContain("task_input");
  });

  it("asks about running as administrator in those words", () => {
    render(<ApprovalCard step={{ ...command, approval: { ...command.approval!, tool: "run_as_admin" } }} t={t} />);
    expect(screen.getByText("Run this command as administrator?")).toBeTruthy();
  });

  it("offers only once for a command that cannot be remembered safely", () => {
    const unreadable: SearchStep = {
      ...command,
      approval: { ...command.approval!, target: "echo $(whoami)", allows: [] },
    };
    render(<ApprovalCard step={unreadable} t={t} />);

    expect(screen.getByRole("button", { name: "Allow once" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /allow for this task/i })).toBeNull();
    expect(screen.queryByRole("button", { name: /always allow/i })).toBeNull();
  });
});

describe("a command that would run on this computer because no sandbox is ready", () => {
  const fallback = (sandbox: "notSetUp" | "failed" | "unavailable" | "mac", rerouted?: true): SearchStep => ({
    ...waiting,
    approval: { id: "step-1", tool: "request_outside_sandbox", target: "make test", reason: "", kind: "command", allows: [], sandbox, rerouted },
  });

  it("offers the setup with its size, then this one command, then No, and never Always", () => {
    sandbox.status = { state: "missing", bytes: 164_000_000 };
    const onAnswer = vi.fn();
    render(<ApprovalCard step={fallback("notSetUp")} t={t} onAnswer={onAnswer} />);
    const buttons = screen.getAllByRole("button").map((button) => button.textContent);
    expect(buttons).toEqual(["Set up the sandbox (164 MB)1", "Run once on this computer2", "Don't3"]);
    expect(screen.getByText("The sandbox is not set up yet.")).toBeTruthy();
    expect(screen.getByText(/from its GitHub releases and checks it against the hash/)).toBeTruthy();
    screen.getByRole("button", { name: /Set up the sandbox/ }).click();
    expect(onAnswer).toHaveBeenCalledWith("step-1", "sandbox");
  });

  it("offers WSL's step where WSL is missing", () => {
    sandbox.status = { state: "needsWsl", reason: "noWsl", bytes: 154_000_000 };
    render(<ApprovalCard step={fallback("notSetUp")} t={t} />);
    expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual(["Set up WSL1", "Run once on this computer2", "Don't3"]);
  });

  it.each([
    ["failed", { state: "failed", error: "E_UNEXPECTED" }, "The sandbox is not working: E_UNEXPECTED"],
    ["unavailable", { state: "unavailable", reason: "noKvm" }, "The sandbox cannot start here. The line above the message box says why."],
  ] as const)("names why when the sandbox is %s, and offers only this one command or No", (place, status, why) => {
    sandbox.status = status;
    render(<ApprovalCard step={fallback(place)} t={t} />);
    expect(screen.getByText(why)).toBeTruthy();
    expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual(["Run once on this computer1", "Don't2"]);
  });

  it("on a Mac offers only this one command or No", () => {
    sandbox.status = { state: "macos" };
    render(<ApprovalCard step={fallback("mac")} t={t} />);
    expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual(["Run once on this computer1", "Don't2"]);
  });

  it("on an Apple silicon Mac names the kernel and the unpacked size it agrees to", () => {
    sandbox.mac = true;
    sandbox.status = { state: "missing", bytes: 188_000_000 };
    render(<ApprovalCard step={fallback("notSetUp")} t={t} />);
    expect(screen.getByText(/the Linux kernel that starts it, about 188 MB in all/)).toBeTruthy();
    expect(screen.getByText(/about 4.6 GB on this Mac/)).toBeTruthy();
  });

  it("asks plainly for a rerouted run_command once the sandbox becomes ready while it waits, since it then runs there", () => {
    sandbox.status = { state: "missing", bytes: 164_000_000 };
    const onAnswer = vi.fn();
    const { rerender } = render(<ApprovalCard step={fallback("notSetUp", true)} t={t} onAnswer={onAnswer} />);
    expect(screen.getByText("The sandbox is not set up yet.")).toBeTruthy();

    sandbox.status = { state: "ready" };
    rerender(<ApprovalCard step={fallback("notSetUp", true)} t={t} onAnswer={onAnswer} />);
    expect(screen.queryByText("The sandbox is not set up yet.")).toBeNull();
    expect(screen.queryByText(/on this computer/)).toBeNull();
    expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual(["Allow once1", "Don't2"]);
    screen.getByRole("button", { name: /Allow once/ }).click();
    expect(onAnswer).toHaveBeenCalledWith("step-1", "once");
  });

  it("keeps saying a direct request runs on this computer after the sandbox becomes ready while it waits", () => {
    sandbox.status = { state: "missing", bytes: 164_000_000 };
    const onAnswer = vi.fn();
    const { rerender } = render(<ApprovalCard step={fallback("notSetUp")} t={t} onAnswer={onAnswer} />);

    sandbox.status = { state: "ready" };
    rerender(<ApprovalCard step={fallback("notSetUp")} t={t} onAnswer={onAnswer} />);
    expect(screen.queryByText("The sandbox is not set up yet.")).toBeNull();
    expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual(["Run once on this computer1", "Don't2"]);
    screen.getByRole("button", { name: /Run once on this computer/ }).click();
    expect(onAnswer).toHaveBeenCalledWith("step-1", "once");
  });
});

describe("a command that tries to hide what it does", () => {
  const command = (target: string, extra: Partial<NonNullable<SearchStep["approval"]>> = {}) => {
    sandbox.status = { state: "ready" } as SandboxStatus;
    const approval = { ...waiting.approval!, tool: "run_command", kind: "command" as const, target, allows: [], ...extra };
    return render(<ApprovalCard step={{ ...waiting, approval }} t={t} />).container;
  };

  it("shows characters that turn the text around or that nobody sees", () => {
    expect(command("echo \u202egpj.tac\u200b").querySelector("pre")!.textContent).toBe("echo ⟨U+202E⟩gpj.tac⟨U+200B⟩");
    expect(command("\t").querySelector("pre")!.textContent).toBe("⟨U+0009⟩");
    expect(command("ls\u00a0\u2800\u3164 ⚠\ufe0f a\ufe0f").querySelector("pre")!.textContent).toBe("ls⟨U+00A0⟩⟨U+2800⟩⟨U+3164⟩ ⚠\ufe0f a⟨U+FE0F⟩");
  });

  it("does not let blank lines push a command out of sight", () => {
    const shown = command(`echo hi${"\n".repeat(61)}rm -rf build`).querySelector("pre")!.textContent;
    expect(shown).toBe("echo hi\n⟨⏎ × 60⟩\nrm -rf build");
  });

  it("says how many lines there are when they do not all fit", () => {
    expect(command("a\nb").textContent).not.toContain("Scroll");
    expect(command(Array.from({ length: 12 }, (_, n) => `echo ${n}`).join("\n")).textContent).toContain("12 lines");
  });

  it("says when it runs outside the sandbox", () => {
    const words = t("approvalOutside");
    expect(command("ls").textContent).not.toContain(words);
    expect(command("ls", { tool: "request_outside_sandbox" }).textContent).toContain(words);
    expect(command("ls", { outside: true }).textContent).toContain(words);
  });

  it("names the tool when the call names nothing", () => {
    expect(command("", { tool: "git_stage" }).querySelector("pre")!.textContent).toBe("git_stage");
  });
});

const filesOps = filesOpsJson as unknown as {
  cases: { input: { ops?: { call: string; path?: string }[] }; expected: { results: { success: boolean; error?: string }[] } }[];
};

describe("a call that would change a file", () => {
  const PAGE = ["<h1>Tides</h1>", "<p>High</p>", "<p>Low</p>", "<p>Slack</p>", "<footer>Harbour</footer>", ""].join("\r\n");
  type Read = { success: boolean; text?: string; dataUrl?: string; error?: string };

  async function ask(change: Partial<AskedChange>, answer: Read | null) {
    const read = vi.fn(async () => answer);
    if (answer) vi.stubGlobal("draggy", { files: { read } });
    const step = { ...waiting, approval: { ...waiting.approval!, tool: "edit_file", target: "site/index.html", change: { workspaceId: "w1", text: "", ...change } } };
    const shown = await act(async () => render(<ApprovalCard step={step} t={t} onAnswer={vi.fn()} />));
    return { read, text: () => shown.container.textContent };
  }
  afterEach(() => vi.unstubAllGlobals());

  it("names the file and shows an edit among the file's own lines", async () => {
    const { read, text } = await ask({ find: "<p>Low</p>", text: "<p>Lowest</p>", times: 1 }, { success: true, text: PAGE });
    expect(read).toHaveBeenCalledWith("w1", "site/index.html");
    expect(screen.getByText("Change index.html")).toBeTruthy();
    expect(text()).not.toContain("edit_file");
    expect(text()).toContain("3-<p>Low</p>");
    expect(text()).toContain("3+<p>Lowest</p>");
    expect(text()).toContain("<h1>Tides</h1>");
  });

  it("shows the lines without numbers when they are not in the file as often as the edit says", async () => {
    const { text } = await ask({ find: "<p>", text: "<p class='tide'>", times: 1 }, { success: true, text: PAGE });
    expect(text()).toContain("+1 -1-<p>+<p class='tide'>");
  });

  it("says when a file is new, when all of it is replaced, and leaves that open when it could not look", async () => {
    await ask({ text: "hello" }, { success: false, error: "There is no index.html." });
    expect(screen.getByText("Create index.html")).toBeTruthy();
    cleanup();
    const { text } = await ask({ text: "hello" }, { success: true, text: PAGE });
    expect(screen.getByText("Replace everything in index.html")).toBeTruthy();
    expect(text()).toContain("<footer>Harbour</footer>");
    cleanup();
    await ask({ text: "hello" }, { success: false, error: "That file is not text." });
    expect(screen.getByText("Write index.html")).toBeTruthy();
    cleanup();
    vi.unstubAllGlobals();
    await ask({ text: "hello" }, null);
    expect(screen.getByText("Write index.html")).toBeTruthy();
  });

  it("folds a long change to a few lines and shows every line on request", async () => {
    const lines = (word: string) => Array.from({ length: 700 }, (_, line) => `${word} ${line}`).join("\n");
    await ask({ text: lines("new") }, { success: true, text: lines("old") });
    expect(screen.queryByText("old 7")).toBeTruthy();
    expect(screen.queryByText("old 8")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: t("showMoreLines") }));
    expect(screen.getByText("old 699")).toBeTruthy();
    expect(screen.getByText("new 699")).toBeTruthy();
  });

  it("names the file while it is still being read, and says what is known when that takes long", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("draggy", { files: { read: () => new Promise(() => {}) } });
    const card = (change: Partial<AskedChange>) => (
      <ApprovalCard step={{ ...waiting, approval: { ...waiting.approval!, tool: "edit_file", target: "index.html", change: { workspaceId: "w1", text: "", ...change } } }} t={t} onAnswer={vi.fn()} />
    );
    render(card({ find: "<p>Low</p>", text: "<p>Lowest</p>" }));
    expect(screen.getByText("Change index.html").className).not.toContain("invisible");
    act(() => void vi.advanceTimersByTime(200));
    expect(screen.getByText("<p>Lowest</p>")).toBeTruthy();
    cleanup();
    render(card({ text: "hello" }));
    act(() => void vi.advanceTimersByTime(200));
    expect(screen.getByText("Write index.html").className).not.toContain("invisible");
    expect(screen.getByText("hello")).toBeTruthy();
    vi.useRealTimers();
  });

  it("calls a file new on the very words the app refuses a missing one with", async () => {
    // Cargo runs the same case against the real refusal, so a new wording there fails here.
    const missing = filesOps.cases.flatMap(({ input, expected }) =>
      (input.ops ?? []).flatMap((op, index) => (op.call === "read" && op.path === "src/missing.ts" ? [expected.results[index]] : [])),
    );
    expect(missing).toHaveLength(1);
    vi.stubGlobal("draggy", { files: { read: async () => missing[0] } });
    const approval = { ...waiting.approval!, tool: "write_file", target: "src/missing.ts", change: { workspaceId: "w1", text: "hello" } };
    await act(async () => render(<ApprovalCard step={{ ...waiting, approval }} t={t} onAnswer={vi.fn()} />));
    expect(screen.getByText("Create missing.ts")).toBeTruthy();
  });

  it("puts only the lines near the view of a very large change on the page", async () => {
    const seen = new Map<Element, (entries: unknown[]) => void>();
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        observe: (node: Element) => void;
        constructor(receive: (entries: unknown[]) => void) {
          this.observe = (node) => void seen.set(node, receive);
        }
        unobserve = () => {};
        disconnect = () => {};
      },
    );
    const lines = (word: string) => Array.from({ length: 20_000 }, (_, line) => `${word} ${line}`).join("\n");
    await ask({ text: lines("new") }, { success: true, text: lines("old") });
    fireEvent.click(screen.getByRole("button", { name: t("showMoreLines") }));
    expect(screen.getByText("old 49")).toBeTruthy();
    expect(screen.queryByText("old 50")).toBeNull();
    const [last, receive] = [...seen].at(-1)!;
    act(() => receive([{ target: last, isIntersecting: true, boundingClientRect: { top: 0, bottom: 9 }, rootBounds: null }]));
    expect(screen.getByText("new 19999")).toBeTruthy();
  });

  it("writes out a character that nobody would see", async () => {
    const { text } = await ask({ text: "safe\u202e" }, { success: false, error: "There is no index.html." });
    expect(text()).toContain("safe⟨U+202E⟩");
  });
});
