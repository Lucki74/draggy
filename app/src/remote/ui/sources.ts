import type { GitSource } from "../../diff/DiffPane";
import { parseDiff } from "../../diff/diffParser";
import type { FileSource } from "../../files/FileTree";
import { swallowed } from "../../logger";
import type { ShellBridge } from "../../terminal/terminalSessions";
import type { GitChange, GitFileChange } from "../../types";
import type { RemoteConnection } from "./connection";
import type { ProjectGit } from "./useGit";
import { refusalText } from "./words";

/** With this few files their lines are counted before one is opened, as on the computer. */
const COUNTED_UP_TO = 5;

type Translate = (key: string) => string;

/** The project's files, by their path from its folder. */
export function filesOf(connection: RemoteConnection, t: Translate): FileSource {
  const refused = (error: unknown) => ({ success: false, error: refusalText(error, t) });
  return {
    list: async (workspaceId, path = "") => {
      try {
        const listed = await connection.call("files.list", { workspaceId, path });
        return { success: true, entries: listed.map((entry) => ({ ...entry, path: path ? `${path}/${entry.name}` : entry.name })) };
      } catch (error) {
        return refused(error);
      }
    },
    read: async (workspaceId, path) => {
      try {
        const { text, dataUrl } = await connection.call("files.read", { workspaceId, path });
        return { success: true, text, dataUrl, isImage: Boolean(dataUrl) };
      } catch (error) {
        return refused(error);
      }
    },
  };
}

/** The project's changes for the app's own pane. A new one is made for each status, so the pane reads again. */
export function gitOf(connection: RemoteConnection, git: ProjectGit, t: Translate, fail: (error: unknown) => void): GitSource {
  const files = git.status?.files ?? [];
  const withLines = async (workspaceId: string, { path, from, kind }: GitChange): Promise<GitFileChange> => {
    const diff = await connection.call("git.diff", { workspaceId, path });
    const parts = parseDiff(diff);
    const sum = (side: "added" | "removed") => parts.reduce((total, part) => total + part[side], 0);
    return { path, from: from ?? undefined, kind, diff, added: sum("added"), removed: sum("removed"), binary: parts.some((part) => part.binary) };
  };
  return {
    changes: async (workspaceId, { path }) => {
      if (path !== undefined) {
        const asked = files.filter((file) => file.path === path).map((file) => withLines(workspaceId, file));
        return Promise.all(asked).then(
          (read) => ({ success: true, files: read }),
          (error: unknown) => {
            fail(error);
            throw error;
          },
        );
      }
      const bare = files.map(({ path, from, kind }): GitFileChange => ({ path, from: from ?? undefined, kind }));
      if (files.length > COUNTED_UP_TO) return { success: true, files: bare };
      const counted = await Promise.allSettled(files.map((file) => withLines(workspaceId, file)));
      return { success: true, files: counted.map((one, at) => (one.status === "fulfilled" ? one.value : bare[at])) };
    },
    // The title bar shows the same status, so it is read again there, and the pane follows it.
    status: async () => {
      git.refresh();
      return { success: false, available: true, isRepo: true };
    },
    branches: async (workspaceId) => ({ success: true, branches: await connection.call("git.branches", { workspaceId }) }),
    checkout: async (workspaceId, branch) => {
      try {
        await connection.call("git.checkout", { workspaceId, branch });
        return { success: true };
      } catch (error) {
        return { success: false, error: refusalText(error, t) };
      }
    },
  };
}

/** Shells on the computer. It closes them when the link goes, and a returning device finds none. */
export function shellsOf(connection: RemoteConnection, fail: (error: unknown) => void): ShellBridge {
  const open = new Set<string>();
  return {
    list: async () => ({ success: true, shells: [] }),
    open: async (workspaceId, options) => {
      const { terminalId } = await connection.call("terminal.open", { workspaceId, cols: options?.cols ?? 80, rows: options?.rows ?? 24 });
      open.add(terminalId);
      return { success: true, id: terminalId };
    },
    write: (terminalId, data) => {
      if (open.has(terminalId)) connection.call("terminal.write", { terminalId, data }).catch(fail);
    },
    resize: async (terminalId, cols, rows) => {
      if (open.has(terminalId)) await connection.call("terminal.resize", { terminalId, cols, rows }).catch(swallowed("remote", "the next resize sends the size again"));
      return { success: true };
    },
    close: async (terminalId) => {
      if (open.delete(terminalId)) await connection.call("terminal.close", { terminalId }).catch(swallowed("remote", "the computer closes the terminal with the connection"));
      return { success: true };
    },
    onData: (callback) =>
      connection.on("terminal", (event) => {
        if ("data" in event) callback({ id: event.terminalId, data: event.data });
      }),
    onExit: (callback) => {
      const stopListening = connection.on("terminal", (event) => {
        if (!("exitCode" in event)) return;
        open.delete(event.terminalId);
        callback({ id: event.terminalId, exitCode: event.exitCode });
      });
      const stopWatching = connection.onStatus((status) => {
        if (status === "connected") return;
        for (const id of open) callback({ id });
        open.clear();
      });
      return () => {
        stopListening();
        stopWatching();
      };
    },
  };
}
