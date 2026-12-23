import { useEffect, useRef, useState } from "react";
import { swallowed } from "../../logger";
import { createTerminalView, type TerminalView } from "../../terminal/xtermView";
import { Icon } from "../../ui";
import { openExternal } from "./links";
import { useRemoteTools } from "./remoteContext";
import { withControl } from "./terminalKeys";

const KEYS = [
  { label: "esc", data: "\x1b" },
  { label: "tab", data: "\t" },
] as const;
const ARROWS = [
  { icon: "arrow-left", label: "←", data: "\x1b[D" },
  { icon: "arrow-down", label: "↓", data: "\x1b[B" },
  { icon: "arrow-up", label: "↑", data: "\x1b[A" },
  { icon: "arrow-right", label: "→", data: "\x1b[C" },
] as const;
const closeFailed = swallowed("remote", "the computer closes the terminal with the connection");

/** A shell in the project. A phone types in a field of its own, since its keyboard cannot reach the screen above. */
export function RemoteTerminal({ workspaceId, shown, touch }: { workspaceId: string; shown: boolean; touch: boolean }) {
  const { connection, t, fail } = useRemoteTools();
  const screen = useRef<HTMLDivElement>(null);
  const view = useRef<TerminalView | null>(null);
  const terminalId = useRef<string | null>(null);
  const [run, setRun] = useState(0);
  const [ended, setEnded] = useState(false);
  const [line, setLine] = useState("");
  const [control, setControl] = useState(false);

  useEffect(() => {
    const container = screen.current;
    if (!container) return;
    let gone = false;
    const early: { terminalId: string; data: string }[] = [];
    const write = (data: string) => {
      if (terminalId.current) connection.call("terminal.write", { terminalId: terminalId.current, data }).catch(fail);
    };
    const stopListening = connection.on("terminal", (event) => {
      if ("exitCode" in event) {
        if (event.terminalId === terminalId.current) {
          terminalId.current = null;
          setEnded(true);
        }
      } else if (event.terminalId === terminalId.current) view.current?.write(event.data);
      // The first prompt can arrive before the answer that names this terminal.
      else if (!terminalId.current) early.push(event);
    });

    // The computer closes a device's shells with its connection, so a returning phone has none.
    const stopWatching = connection.onStatus(() => {
      if (connection.status === "connected" || !terminalId.current) return;
      terminalId.current = null;
      setEnded(true);
    });

    const open = async () => {
      const created = await createTerminalView(container, { onInput: write, onLink: openExternal });
      if (gone) return created.dispose();
      view.current = created;
      const size = created.fit() ?? { cols: 80, rows: 24 };
      const answer = await connection.call("terminal.open", { workspaceId, ...size });
      if (gone) {
        connection.call("terminal.close", answer).catch(closeFailed);
        return;
      }
      terminalId.current = answer.terminalId;
      for (const event of early) if (event.terminalId === answer.terminalId) created.write(event.data);
    };
    open().catch((error: unknown) => {
      if (gone) return;
      fail(error);
      setEnded(true);
    });

    const watcher = new ResizeObserver(() => {
      const size = container.clientHeight ? view.current?.fit() : null;
      if (size && terminalId.current) connection.call("terminal.resize", { terminalId: terminalId.current, ...size }).catch(swallowed("remote", "the next resize sends the size again"));
    });
    watcher.observe(container);
    return () => {
      gone = true;
      stopListening();
      stopWatching();
      watcher.disconnect();
      if (terminalId.current) connection.call("terminal.close", { terminalId: terminalId.current }).catch(closeFailed);
      terminalId.current = null;
      view.current?.dispose();
      view.current = null;
    };
  }, [connection, workspaceId, run, fail]);

  useEffect(() => {
    if (shown && !touch) view.current?.focus();
  }, [shown, touch]);

  const type = (data: string) => {
    if (terminalId.current) connection.call("terminal.write", { terminalId: terminalId.current, data }).catch(fail);
  };
  const onLine = (text: string) => {
    if (!control) return setLine(text);
    setControl(false);
    // The field may already hold text, so the new character is the one that was not there.
    const typed = text.length > line.length ? text[text.length - 1] : "";
    if (typed) type(withControl(typed));
  };

  return (
    <div className="r-terminal" hidden={!shown}>
      <div className="r-screen" ref={screen} />
      {ended && (
        <button
          type="button"
          className="r-btn"
          onClick={() => {
            setEnded(false);
            setRun(run + 1);
          }}
        >
          {t("remoteNewTerminal")}
        </button>
      )}
      {touch && !ended && (
        <>
          <div className="r-keys">
            {KEYS.map((key) => (
              <button key={key.label} type="button" onClick={() => type(key.data)}>
                {key.label}
              </button>
            ))}
            <button type="button" aria-pressed={control} onClick={() => setControl(!control)}>
              ctrl
            </button>
            {ARROWS.map((key) => (
              <button key={key.icon} type="button" aria-label={key.label} onClick={() => type(key.data)}>
                <Icon name={key.icon} size={18} />
              </button>
            ))}
          </div>
          <form
            className="r-type"
            onSubmit={(event) => {
              event.preventDefault();
              type(`${line}\r`);
              setLine("");
            }}
          >
            <span aria-hidden="true">&gt;</span>
            <input
              value={line}
              aria-label={t("terminal")}
              autoCapitalize="none"
              autoCorrect="off"
              autoComplete="off"
              spellCheck={false}
              enterKeyHint="send"
              onChange={(event) => onLine(event.target.value)}
            />
          </form>
        </>
      )}
    </div>
  );
}
