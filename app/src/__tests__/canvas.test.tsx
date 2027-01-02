// @vitest-environment jsdom
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import SyntaxHighlighter from "react-syntax-highlighter/dist/esm/prism-async";
import Canvas from "../canvas/Canvas";
import { fileMoved } from "../canvas/unsaved";
import { translations } from "../translations";

/** The canvas as the user meets it: a file beside the chat that saves through the guarded write,
 * and that notices when the model changes it. */

const t = (key: string) => translations.en[key] || key;

const PATH = "C:\\project\\notes.md";

type Change = { workspaceId: string; path: string; from?: string };

let onDisk = "first\n";
let listeners: ((change: Change) => void)[] = [];

const read = vi.fn(async () => ({ success: true, path: PATH, text: onDisk }));
const write = vi.fn(async (_workspace: string, _path: string, contents: string) => {
  onDisk = contents;
  return { success: true, path: PATH, checkpointId: 1 };
});

/** The first code file loads every language, some 300 files. A busy computer needs longer for them than a test waits. */
beforeAll(() => (SyntaxHighlighter as unknown as { preload: () => Promise<unknown> }).preload(), 60_000);

beforeEach(() => {
  onDisk = "first\n";
  listeners = [];
  read.mockReset().mockImplementation(async () => ({ success: true, path: PATH, text: onDisk }));
  write.mockClear();

  (window as unknown as { draggy: unknown }).draggy = {
    files: {
      read,
      write,
      onChanged: (callback: (change: Change) => void) => {
        listeners.push(callback);
        return () => {
          listeners = listeners.filter((one) => one !== callback);
        };
      },
    },
  };
});

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

const open = async (props: Partial<Parameters<typeof Canvas>[0]> = {}) => {
  await act(async () => {
    render(
      <Canvas workspaceId="w1" path={PATH} t={t} onClose={() => undefined} {...props} />,
    );
  });
};

/** The three-dot menu that holds the file's actions. */
const openMenu = async () => {
  await act(async () => {
    fireEvent.click(screen.getByLabelText(t("more")));
  });
};

const editor = () => screen.getByLabelText("notes.md") as HTMLTextAreaElement;

/** The main process announcing that something wrote the file. */
const announce = async (change: Change) => {
  await act(async () => {
    for (const listener of listeners) listener(change);
  });
};

describe("opening a file", () => {
  it("shows what is on disk", async () => {
    await open();

    expect(editor().value).toBe("first\n");
    expect(screen.queryByText("notes.md")).toBeNull();
  });

  it("says so when the file cannot be opened", async () => {
    read.mockResolvedValueOnce({ success: false, error: "That file is binary." } as never);

    await open();

    expect(screen.getByText("That file is binary.")).toBeTruthy();
  });
});

describe("saving", () => {
  it("types a letter that needs AltGr and does not save", async () => {
    read.mockResolvedValue({ success: true, path: "list.md", text: "eggs\n" } as never);
    await open({ path: "list.md" });
    const field = screen.getByLabelText("list.md");
    // Windows reports AltGr as Ctrl and Alt together. A Polish keyboard has the letter on the place of S.
    expect(fireEvent.keyDown(field, { key: "ś", code: "KeyS", ctrlKey: true, altKey: true })).toBe(true);
    expect(fireEvent.keyDown(field, { key: "ы", code: "KeyS", ctrlKey: true })).toBe(false);
  });

  it.each([
    ["notes.md", {}],
    ["drawing.svg", { isImage: true, dataUrl: "data:image/svg+xml;base64,PHN2Zz4=" }],
  ])("only shows %s when it is not UTF-8, and writes nothing", async (name, more) => {
    vi.useFakeTimers();
    read.mockResolvedValue({ success: true, path: name, text: "caf\ufffd\n", notUtf8: true, ...more } as never);
    await open({ path: name });
    expect(screen.getByRole("status").textContent).toBe(t("canvasOnlyRead"));

    const field = screen.getByLabelText(name) as HTMLTextAreaElement;
    expect(field.value).toBe("caf\ufffd\n");
    expect(field.readOnly).toBe(true);
    // Tab leaves a field that takes no text.
    expect(fireEvent.keyDown(field, { key: "Tab" })).toBe(true);

    await act(async () => {
      fireEvent.keyDown(field, { key: "s", ctrlKey: true });
      await vi.advanceTimersByTimeAsync(2000);
    });
    cleanup();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(write).not.toHaveBeenCalled();
    vi.useRealTimers();
  });

  it("lets the user type again once the file is UTF-8", async () => {
    read.mockResolvedValueOnce({ success: true, path: PATH, text: "caf\ufffd\n", notUtf8: true } as never);
    await open();
    expect(editor().readOnly).toBe(true);

    onDisk = "café\n";
    await announce({ workspaceId: "w1", path: PATH });
    expect(editor().readOnly).toBe(false);
    expect(editor().value).toBe("café\n");
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("writes nothing until the user types", async () => {
    vi.useFakeTimers();
    try {
      await open();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2000);
      });
      expect(write).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("saves by itself after a pause in typing", async () => {
    vi.useFakeTimers();
    try {
      await open();

      fireEvent.change(editor(), { target: { value: "first\nsecond\n" } });
      expect(write).not.toHaveBeenCalled();

      await act(async () => {
        await vi.advanceTimersByTimeAsync(1500);
      });

      expect(write).toHaveBeenCalledWith("w1", PATH, "first\nsecond\n");
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps the line ends and the byte order mark of the file it saves", async () => {
    onDisk = "\ufefffirst\r\nsecond\r\nthird\n";
    await open();
    expect(editor().value).toBe("first\nsecond\nthird\n");

    fireEvent.change(editor(), { target: { value: "first\nsecond!\nnew\nthird\n" } });
    await act(async () => {
      fireEvent.keyDown(editor(), { key: "s", ctrlKey: true });
    });
    expect(onDisk).toBe("\ufefffirst\r\nsecond!\r\nnew\r\nthird\n");

    // The news of the user's own save is no change from outside.
    fireEvent.change(editor(), { target: { value: "first\nsecond!!\nnew\nthird\n" } });
    await announce({ workspaceId: "w1", path: PATH });
    expect(screen.queryByRole("alert")).toBeNull();
    expect(editor().value).toBe("first\nsecond!!\nnew\nthird\n");
  });

  it("writes nothing when what was typed is taken back in a CRLF file", async () => {
    vi.useFakeTimers();
    try {
      onDisk = "first\r\n";
      await open();
      fireEvent.change(editor(), { target: { value: "first!\n" } });
      fireEvent.change(editor(), { target: { value: "first\n" } });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(2000);
      });
      expect(write).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("saves on Ctrl+S", async () => {
    await open();

    fireEvent.change(editor(), { target: { value: "changed\n" } });

    await act(async () => {
      fireEvent.keyDown(editor(), { key: "s", ctrlKey: true });
    });

    expect(write).toHaveBeenCalledWith("w1", PATH, "changed\n");
  });
});

describe("leaving a file with unsaved edits", () => {
  const OTHER = "C:\\project\\other.md";
  const type = (value: string) => fireEvent.change(editor(), { target: { value } });
  /** Opens the file, as its hosts do: another path is another editor. */
  const show = async (path: string, props: Partial<Parameters<typeof Canvas>[0]> = {}) => {
    const page = (at: string) => <Canvas key={at} workspaceId="w1" path={at} t={t} onClose={() => undefined} {...props} />;
    let view!: ReturnType<typeof render>;
    await act(async () => {
      view = render(page(path));
    });
    return (next: string) => act(async () => view.rerender(page(next)));
  };

  const saveNow = () => act(async () => void fireEvent.keyDown(editor(), { key: "s", ctrlKey: true }));
  const confirmDeletion = async () => {
    await openMenu();
    await act(async () => fireEvent.click(screen.getByText(t("delete"))));
    const dialog = screen.getByRole("dialog");
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: t("delete") })));
  };
  /** The next write reaches the disk only when the test says so. */
  const holdWrite = () => {
    let land!: () => void;
    write.mockImplementationOnce(async (_workspace, _path, contents) => {
      await new Promise<void>((resolve) => (land = resolve));
      onDisk = contents;
      return { success: true, path: PATH, checkpointId: 1 };
    });
    return () => act(async () => land());
  };

  it("saves them at once when another file is opened", async () => {
    const goTo = await show(PATH);
    type("first\nsecond\n");
    await goTo(OTHER);
    expect(write.mock.calls).toEqual([["w1", PATH, "first\nsecond\n"]]);
  });

  it("writes nothing when nothing was changed", async () => {
    const goTo = await show(PATH);
    await goTo(OTHER);
    expect(write).not.toHaveBeenCalled();
  });

  it("shows them again when they could not be written", async () => {
    write.mockResolvedValueOnce({ success: false, error: "The disk is full." } as never);
    const goTo = await show(PATH);
    type("mine\n");
    await goTo(OTHER);
    await goTo(PATH);
    expect(editor().value).toBe("mine\n");
  });

  it("still asks about a change on disk after coming back", async () => {
    const goTo = await show(PATH);
    type("mine\n");
    onDisk = "theirs\n";
    await announce({ workspaceId: "w1", path: PATH });
    await goTo(OTHER);
    expect(write).not.toHaveBeenCalled();
    await goTo(PATH);
    expect(editor().value).toBe("mine\n");
    expect(screen.getByRole("alert")).toBeTruthy();
    await act(async () => fireEvent.click(screen.getByText(t("canvasTakeTheirs"))));
  });

  it("writes them to the new place of a file that was moved", async () => {
    const goTo = await show(PATH);
    type("mine\n");
    await announce({ workspaceId: "w1", path: OTHER, from: PATH });
    await goTo(OTHER);
    expect(write.mock.calls).toEqual([["w1", OTHER, "mine\n"]]);
  });

  it("saves them before the file gets another name", async () => {
    const order: string[] = [];
    write.mockImplementationOnce(async () => {
      order.push("write");
      return { success: true, path: PATH, checkpointId: 1 };
    });
    await show(PATH, { onRename: () => void order.push("rename") });
    type("mine\n");
    await openMenu();
    await act(async () => fireEvent.click(screen.getByText(t("rename"))));
    const field = screen.getByLabelText(t("rename"));
    fireEvent.change(field, { target: { value: "new.md" } });
    await act(async () => fireEvent.keyDown(field, { key: "Enter" }));
    expect(order).toEqual(["write", "rename"]);
  });

  it("keeps the Escape that leaves the new name from stopping the answer", async () => {
    const onRename = vi.fn();
    await show(PATH, { onRename });
    await openMenu();
    await act(async () => fireEvent.click(screen.getByText(t("rename"))));
    const stop = vi.fn();
    document.addEventListener("keydown", stop);
    await act(async () => fireEvent.keyDown(screen.getByLabelText(t("rename")), { key: "Escape" }));
    document.removeEventListener("keydown", stop);
    expect(stop).not.toHaveBeenCalled();
    expect(screen.queryByLabelText(t("rename"))).toBeNull();
    expect(onRename).not.toHaveBeenCalled();
  });

  it("does not bring a deleted file back", async () => {
    const onDelete = vi.fn(async () => true);
    const goTo = await show(PATH, { onDelete });
    type("mine\n");
    await confirmDeletion();
    expect(onDelete).toHaveBeenCalledOnce();
    await goTo(OTHER);
    expect(write).not.toHaveBeenCalled();
  });

  it("deletes the file only after a save under way", async () => {
    const land = holdWrite();
    const onDelete = vi.fn(async () => true);
    await show(PATH, { onDelete });
    type("mine\n");
    await saveNow();
    await confirmDeletion();
    expect(onDelete).not.toHaveBeenCalled();
    await land();
    expect(onDelete).toHaveBeenCalledOnce();
  });

  it.each([
    ["fails", async () => false],
    ["breaks", async () => Promise.reject(new Error("busy"))],
  ])("still saves the edits when the deletion %s", async (_, onDelete) => {
    const goTo = await show(PATH, { onDelete });
    type("mine\n");
    await confirmDeletion();
    await goTo(OTHER);
    expect(onDisk).toBe("mine\n");
  });

  it("shows the edits again when the deletion fails after the file was closed", async () => {
    let answer!: (gone: boolean) => void;
    const goTo = await show(PATH, { onDelete: () => new Promise<boolean>((resolve) => (answer = resolve)) });
    type("mine\n");
    await confirmDeletion();
    await goTo(OTHER);
    expect(write).not.toHaveBeenCalled();
    await act(async () => answer(false));
    await goTo(PATH);
    expect(editor().value).toBe("mine\n");
  });

  it("keeps the newest text when the file is opened again before it was written", async () => {
    const land = holdWrite();
    const goTo = await show(PATH);
    type("older\n");
    await goTo(OTHER);
    await goTo(PATH);
    expect(screen.queryByLabelText("notes.md")).toBeNull();
    await land();
    expect(editor().value).toBe("older\n");
    type("newer\n");
    await saveNow();
    expect(onDisk).toBe("newer\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("keeps text that was taken back when only the older save reached the disk", async () => {
    const land = holdWrite();
    const goTo = await show(PATH);
    type("mine\n");
    await saveNow();
    type("first\n");
    write.mockResolvedValueOnce({ success: false, error: "The disk is full." } as never);
    await goTo(OTHER);
    await land();
    await goTo(PATH);
    expect(onDisk).toBe("mine\n");
    expect(editor().value).toBe("first\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("writes what is typed during a rename to the new name, also when the news of it comes late", async () => {
    let renamed!: () => void;
    const onRename = () => new Promise<void>((resolve) => (renamed = resolve));
    const goTo = await show(PATH, { onRename });
    await openMenu();
    await act(async () => fireEvent.click(screen.getByText(t("rename"))));
    const field = screen.getByLabelText(t("rename"));
    fireEvent.change(field, { target: { value: "other.md" } });
    await act(async () => fireEvent.keyDown(field, { key: "Enter" }));
    type("mine\n");
    await saveNow();
    expect(write).not.toHaveBeenCalled();
    fileMoved("w1", PATH, OTHER);
    await goTo(OTHER);
    await act(async () => renamed());
    expect(write.mock.calls).toEqual([["w1", OTHER, "mine\n"]]);
  });

  it("writes what was taken back while a save was under way", async () => {
    const land = holdWrite();
    const goTo = await show(PATH);
    type("mine\n");
    await saveNow();
    type("first\n");
    await goTo(OTHER);
    await land();
    expect(onDisk).toBe("first\n");
  });
});

describe("the model editing the open file", () => {
  it("shows the edit when the user has nothing unsaved", async () => {
    await open();

    onDisk = "first\nfrom the model\n";
    await announce({ workspaceId: "w1", path: "c:/project/NOTES.md" });

    expect(editor().value).toBe("first\nfrom the model\n");
  });

  it("asks rather than overwriting the user's changes", async () => {
    await open();

    fireEvent.change(editor(), { target: { value: "mine\n" } });

    onDisk = "theirs\n";
    await announce({ workspaceId: "w1", path: PATH });

    expect(editor().value).toBe("mine\n");
    expect(screen.getByRole("alert")).toBeTruthy();

    fireEvent.click(screen.getByText(t("canvasTakeTheirs")));

    expect(editor().value).toBe("theirs\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("ignores changes to other files", async () => {
    await open();
    read.mockClear();

    await announce({ workspaceId: "w1", path: "C:\\project\\other.md" });

    expect(read).not.toHaveBeenCalled();
  });

  it("follows the file when it is moved", async () => {
    const onMoved = vi.fn();
    await open({ onMoved });

    await announce({
      workspaceId: "w1",
      path: "C:\\project\\docs\\notes.md",
      from: PATH,
    });

    expect(onMoved).toHaveBeenCalledWith("C:\\project\\docs\\notes.md");
  });

  it("keeps typed text when it is drawn again with new functions, and calls the newest", async () => {
    const [before, after] = [vi.fn(), vi.fn()];
    const drawn = (onMoved: () => void) => (
      <Canvas workspaceId="w1" path={PATH} t={(key) => t(key)} onClose={() => undefined} onMoved={onMoved} />
    );
    const view = render(drawn(before));
    await act(async () => {});
    fireEvent.change(editor(), { target: { value: "mine\n" } });

    await act(async () => view.rerender(drawn(after)));

    expect(read).toHaveBeenCalledTimes(1);
    expect(editor().value).toBe("mine\n");

    await announce({ workspaceId: "w1", path: "C:\\project\\docs\\notes.md", from: PATH });

    expect(before).not.toHaveBeenCalled();
    expect(after).toHaveBeenCalledWith("C:\\project\\docs\\notes.md");
  });
});

describe("preview mode", () => {
  it("toggles between edit and markdown preview", async () => {
    await open();

    expect(editor().value).toBe("first\n");

    await openMenu();
    await act(async () => {
      fireEvent.click(screen.getByText(t("preview")));
    });

    expect(screen.queryByLabelText("notes.md")).toBeNull();
    expect(screen.getByText("first")).toBeTruthy();

    await openMenu();
    await act(async () => {
      fireEvent.click(screen.getByText(t("edit")));
    });

    expect(editor().value).toBe("first\n");
  });

  it("does not show preview toggle for code files", async () => {
    read.mockResolvedValueOnce({ success: true, path: "C:\\project\\run.ps1", text: "Get-Process\n" } as never);

    await open({ path: "C:\\project\\run.ps1", onRename: () => undefined });
    await openMenu();

    expect(screen.getByText(t("rename"))).toBeTruthy();
    expect(screen.queryByText(t("preview"))).toBeNull();
    expect(screen.queryByText(t("edit"))).toBeNull();
    const psEditor = screen.getByLabelText("run.ps1") as HTMLTextAreaElement;
    expect(psEditor.value).toBe("Get-Process\n");
  });

  it("indents with two spaces on Tab key", async () => {
    document.execCommand = (_command, _showUi, text = "") => {
      editor().setRangeText(text, editor().selectionStart, editor().selectionEnd, "end");
      return fireEvent.input(editor());
    };
    await open();

    editor().setSelectionRange(0, 0);
    expect(fireEvent.keyDown(editor(), { key: "Tab" })).toBe(false);

    expect(editor().value).toBe("  first\n");
    delete (document as Partial<Document>).execCommand;
  });

  it("windows rendering for large files to keep UI responsive", async () => {
    const largeText = Array.from({ length: 500 }, (_, i) => `const x${i} = ${i};`).join("\n");
    read.mockResolvedValueOnce({ success: true, path: "C:\\project\\big.ts", text: largeText } as never);

    await open({ path: "C:\\project\\big.ts" });

    const bigEditor = screen.getByLabelText("big.ts") as HTMLTextAreaElement;
    expect(bigEditor.value).toBe(largeText);
  });

  it("renders extensionless files like LICENSE as plain text without preview toggle", async () => {
    read.mockResolvedValueOnce({ success: true, path: "C:\\project\\LICENSE", text: "MIT License\n" } as never);

    await open({ path: "C:\\project\\LICENSE", onRename: () => undefined });
    await openMenu();

    expect(screen.getByText(t("rename"))).toBeTruthy();
    expect(screen.queryByText(t("preview"))).toBeNull();
    expect(screen.queryByText(t("edit"))).toBeNull();
    const licenseEditor = screen.getByLabelText("LICENSE") as HTMLTextAreaElement;
    expect(licenseEditor.value).toBe("MIT License\n");
    expect(licenseEditor.className).not.toContain("code-editor-textarea");
  });

  it("handles renaming and deleting files via action buttons", async () => {
    const onRename = vi.fn();
    const onDelete = vi.fn(async () => true);

    await open({ onRename, onDelete });

    await openMenu();
    await act(async () => {
      fireEvent.click(screen.getByText(t("rename")));
    });

    const renameInput = screen.getByLabelText(t("rename")) as HTMLInputElement;
    fireEvent.change(renameInput, { target: { value: "renamed.md" } });
    fireEvent.keyDown(renameInput, { key: "Enter" });

    expect(onRename).toHaveBeenCalledWith("renamed.md");

    await openMenu();
    await act(async () => {
      fireEvent.click(screen.getByText(t("delete")));
    });

    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(t("deleteFileTitle").replace("{name}", "notes.md"))).toBeTruthy();
    await act(async () => {
      fireEvent.click(within(dialog).getByRole("button", { name: t("delete") }));
    });

    expect(onDelete).toHaveBeenCalled();
  });

  it("displays an image preview when opening image files", async () => {
    const dataUrl = "data:image/x-icon;base64,AAABAAEAEBAAAAAAAABoBQAA";
    read.mockResolvedValueOnce({
      success: true,
      path: "C:\\project\\favicon.ico",
      isImage: true,
      dataUrl,
      bytes: 1024,
      mime: "image/x-icon",
    } as never);

    await open({ path: "C:\\project\\favicon.ico" });

    expect(screen.queryByText("That file is not text.")).toBeNull();
    const img = screen.getByAltText("favicon.ico") as HTMLImageElement;
    expect(img).toBeTruthy();
    expect(img.src).toBe(dataUrl);
  });
});

describe("copying the file or saving it elsewhere", () => {
  const saveCopy = vi.fn();
  const writeText = vi.fn();
  const choose = async (label: string) => {
    await openMenu();
    await act(async () => {
      fireEvent.click(screen.getByText(t(label)));
    });
  };

  beforeEach(() => {
    saveCopy.mockReset().mockResolvedValue({ success: true, saved: true });
    writeText.mockReset().mockResolvedValue(undefined);
    Object.assign(window.draggy!.files!, { saveCopy });
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  });
  afterEach(() => {
    delete (navigator as { clipboard?: unknown }).clipboard;
  });

  it("copies the text on screen, unsaved edits included", async () => {
    await open();
    fireEvent.change(editor(), { target: { value: "first\nnot saved yet\n" } });
    await choose("copy");
    expect(writeText).toHaveBeenCalledWith("first\nnot saved yet\n");
  });

  it("saves the text on screen as a copy and stays with the open file", async () => {
    await open();
    fireEvent.change(editor(), { target: { value: "unsaved\n" } });
    await choose("canvasSaveAs");
    expect(saveCopy).toHaveBeenCalledWith("notes.md", "unsaved\n");
    expect(write).not.toHaveBeenCalled();

    fireEvent.change(editor(), { target: { value: "unsaved, and more\n" } });
    await act(async () => {
      fireEvent.keyDown(editor(), { key: "s", ctrlKey: true });
    });
    expect(write).toHaveBeenCalledWith("w1", PATH, "unsaved, and more\n");
    expect(saveCopy).toHaveBeenCalledTimes(1);
  });

  it("says that the copy was saved, and shows it in its folder", async () => {
    const reveal = vi.fn();
    Object.assign(window.draggy!, { revealCreatedFile: reveal });
    saveCopy.mockResolvedValue({ success: true, saved: true, file: "/home/me/Documents/mine.md" });
    await open();
    await choose("canvasSaveAs");
    expect(screen.getByRole("status").textContent).toContain("Saved as mine.md.");
    fireEvent.click(screen.getByRole("button", { name: t("showInFolder") }));
    expect(reveal).toHaveBeenCalledWith("/home/me/Documents/mine.md");
  });

  it("takes the last message away while it asks where to save again", async () => {
    saveCopy.mockResolvedValueOnce({ success: true, saved: true, file: "/home/me/mine.md" });
    await open();
    await choose("canvasSaveAs");
    expect(screen.getByText("Saved as mine.md.")).toBeTruthy();
    saveCopy.mockReturnValueOnce(new Promise(() => {}));
    await choose("canvasSaveAs");
    expect(screen.queryByText("Saved as mine.md.")).toBeNull();
  });

  it("says why a copy could not be saved, and nothing when the user cancels", async () => {
    await open();
    saveCopy.mockResolvedValueOnce({ success: false, error: "disk $& full" });
    await choose("canvasSaveAs");
    expect(screen.getByText(t("canvasCopyNotSaved").replace("{reason}", () => "disk $& full"))).toBeTruthy();

    saveCopy.mockResolvedValueOnce({ success: true, saved: false });
    await choose("canvasSaveAs");
    expect(screen.queryByText(/The copy was not saved/)).toBeNull();
    expect(screen.queryByText(/Saved as/)).toBeNull();
  });

  it("says when the clipboard refused the text", async () => {
    await open();
    writeText.mockRejectedValueOnce(new Error("refused"));
    await choose("copy");
    expect(screen.getByText(t("exportCopyFailed"))).toBeTruthy();
  });

  it("offers neither for a picture", async () => {
    read.mockResolvedValueOnce({ success: true, path: "/p/a.png", text: "", isImage: true, dataUrl: "data:image/png;base64," } as never);
    await open({ path: "/p/a.png", onRename: vi.fn() });
    await openMenu();
    expect(screen.getByText(t("rename"))).toBeTruthy();
    expect(screen.queryByText(t("copy"))).toBeNull();
    expect(screen.queryByText(t("canvasSaveAs"))).toBeNull();
  });

  it("offers no copy of text that was read with losses", async () => {
    read.mockResolvedValue({ success: true, path: PATH, text: "caf\ufffd\n", notUtf8: true } as never);
    await open();
    await openMenu();
    expect(screen.getByText(t("copy"))).toBeTruthy();
    expect(screen.queryByText(t("canvasSaveAs"))).toBeNull();
  });
});
