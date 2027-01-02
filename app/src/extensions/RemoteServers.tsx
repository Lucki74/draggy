import { useCallback, useEffect, useRef, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Toggle } from "../settings/Controls";
import { addServer } from "../settings/addServer";
import { removeAnyway } from "../settings/removeAnyway";
import { useConfirm } from "../settings/useConfirm";
import { counted, fill } from "../onboarding/text";
import { ExtensionList, ExtensionRow } from "./ExtensionRow";
import type { McpServerConfig, McpServerState } from "../types";
import { backendError } from "../backendErrors";
import { logSwallow } from "../logger";
import { useUnfinished } from "../reload/unfinished";
import type { StatusKind } from "../ui/StatusDot";

interface RemoteServersProps {
  /** Every saved server, of which the ones with a url are shown here. */
  config: Record<string, McpServerConfig>;
  enabled: string[];
  t: (key: string) => string;
  onChanged: () => void;
}

const idFrom = (name: string, url: string) => {
  const source = name.trim() || url.replace(/^https?:\/\//, "");
  return (
    source
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 40) || "remote"
  );
};

/** How the backend says that a server wants a sign-in. */
const SIGN_IN_FIRST = "That server wants you to sign in first.";

type Answer = { success: boolean; state?: McpServerState; error?: string };

/** What was last heard from a server. While it is asked again, the old answer stays. */
interface Contact {
  asking: boolean;
  state?: McpServerState;
}

function statusOf(on: boolean, { asking, state }: Contact, t: (key: string) => string): { kind: StatusKind; text: string } {
  if (!on) return { kind: "idle", text: t("mcpDisabled") };
  if (asking || !state) return { kind: "idle", text: t("serverConnecting") };
  if (state.status === "error") return { kind: "danger", text: t("serverNotConnected") };
  return { kind: "ok", text: `${t("serverConnected")} · ${counted(state.tools.length, t("mcpToolCount_one"), t("mcpToolCount_other"))}` };
}

/** Remote servers, kept apart from the catalogue because they are the only extensions that send
 * anything off this machine, and the screen says so. */
export default function RemoteServers({
  config,
  enabled,
  t,
  onChanged,
}: RemoteServersProps) {
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [rowProblem, setRowProblem] = useState<string | null>(null);
  /** Switches moved here. A slow server holds up the answer, and the switch is not to wait for it. */
  const [switched, setSwitched] = useState<Record<string, boolean | undefined>>({});
  const [contacts, setContacts] = useState<Record<string, Contact>>({});
  /** The number of the last question to each server, as answers may come back out of order. */
  const questions = useRef<Record<string, number>>({});

  useUnfinished("text", adding && Boolean(name.trim() || url.trim()));

  const { ask, dialog } = useConfirm(t);

  const api = window.draggy?.mcp;

  const remotes = Object.entries(config).filter(([, entry]) => Boolean(entry.url));
  const isOn = (id: string) => switched[id] ?? enabled.includes(id);

  /** Does what a server answers to, and keeps its answer unless it was asked something newer meanwhile. */
  const hear = useCallback(async (id: string, ask: () => Promise<Answer>) => {
    const turn = (questions.current[id] ?? 0) + 1;
    questions.current[id] = turn;
    const answer = await ask().catch((error: unknown) => {
      logSwallow("extensions", error, "the row shows it as the reason");
      return { success: false, state: undefined, error: String(error) };
    });
    const state = answer.state ?? (answer.success ? undefined : { id, status: "error", error: answer.error ?? null, tools: [] });
    if (questions.current[id] === turn) setContacts((known) => ({ ...known, [id]: { asking: false, state } }));
    return answer;
  }, []);

  const contact = (id: string, ask: () => Promise<Answer>) => {
    setContacts((known) => ({ ...known, [id]: { ...known[id], asking: true } }));
    return hear(id, ask);
  };

  // A server that is on is asked once when the page shows it, and the page waits for none of them.
  useEffect(() => {
    if (!api) return;
    for (const id of enabled) {
      if (config[id]?.url && !questions.current[id]) void hear(id, () => api.reach(id));
    }
  }, [api, config, enabled, hear]);

  const close = () => {
    setAdding(false);
    setProblem(null);
    setName("");
    setUrl("");
  };

  const add = async () => {
    if (!api || !url.trim()) return;

    const id = idFrom(name, url);
    const saved = await addServer(api, id, {
      enabled: false,
      env: {},
      arguments: {},
      url: url.trim(),
      name: name.trim() || id,
    });

    if (!saved.success) {
      setProblem(backendError(saved.error) || null);
      return;
    }

    close();
    onChanged();
  };

  /** Runs one change and says why it failed, after `failed` when that is given. */
  const act = async (id: string, work: () => Promise<{ success: boolean; error?: string } | undefined>, failed = "") => {
    setBusy(id);
    setRowProblem(null);
    try {
      const answer = await work();
      if (answer && !answer.success) {
        setRowProblem([failed, backendError(answer.error)].filter(Boolean).join(" ") || t("backendMcpNotSaved"));
      }
      onChanged();
    } finally {
      setBusy(null);
    }
  };

  const turn = async (id: string, on: boolean) => {
    if (!api) return;
    setRowProblem(null);
    setSwitched((moved) => ({ ...moved, [id]: on }));
    const answer = await contact(id, () => api.setEnabled(id, on));
    if (!answer.success) {
      setSwitched((moved) => ({ ...moved, [id]: undefined }));
      setRowProblem(backendError(answer.error) || t("backendMcpNotSaved"));
    }
    onChanged();
  };

  const signIn = (id: string, label: string) =>
    act(
      id,
      async () => {
        const answer = await api?.signIn(id);
        if (answer?.state) await contact(id, async () => answer);
        return answer;
      },
      fill(t("mcpSignInFailed"), { name: label }),
    );

  const signOut = (id: string) =>
    act(id, async () => {
      const answer = await api?.signOut(id);
      if (api && isOn(id)) void contact(id, () => api.reach(id));
      return answer;
    });

  const remove = (id: string, label: string, anyway = false): Promise<void> =>
    act(id, async () => {
      const answer = await api?.forget(id, anyway);
      if (answer?.keyStays) ask(removeAnyway(t, label, answer.error, () => void remove(id, label, true)));
      // A new server may get the same id.
      if (answer?.success) {
        setSwitched((moved) => ({ ...moved, [id]: undefined }));
        setContacts(({ [id]: _, ...others }) => others);
        // An answer still on its way is to the deleted one.
        questions.current[id] = (questions.current[id] ?? 0) + 1;
      }
      return answer;
    });

  if (!api) return null;

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-3">
        <Button variant="secondary" size="dense" icon={<Icon name="plus" size={14} />} onClick={() => setAdding(true)}>
          {t("addRemoteServer")}
        </Button>
      </div>

      {remotes.length === 0 ? (
        <p className="px-1 text-[0.8125rem] text-text-secondary">{t("noRemoteServers")}</p>
      ) : (
        <ExtensionList>
          {remotes.map(([id, entry]) => {
            const label = entry.name || id;
            const on = isOn(id);
            const heard = contacts[id] ?? { asking: false };
            const reason = on && heard.state?.status === "error" ? heard.state.error : null;
            return (
              <ExtensionRow
                key={id}
                leading={<Icon name="globe-simple" size={18} className="text-text-tertiary" />}
                name={label}
                status={statusOf(on, heard, t)}
                meta={entry.url}
                note={
                  <>
                    {entry.signInUnsaved && <p className="mt-1.5 text-[0.75rem] leading-4 text-warn">{t("mcpSignInUnsaved")}</p>}
                    {reason !== null && (
                      <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-2">
                        <p role="status" className="min-w-0 text-[0.75rem] leading-4 text-text-secondary wrap-anywhere">
                          {backendError(reason)}
                        </p>
                        {reason === SIGN_IN_FIRST ? (
                          <Button variant="secondary" size="dense" loading={heard.asking || busy === id} onClick={() => void signIn(id, label)}>
                            {t("signIn")}
                          </Button>
                        ) : (
                          <Button variant="secondary" size="dense" loading={heard.asking} onClick={() => void contact(id, () => api.reach(id))}>
                            {t("retry")}
                          </Button>
                        )}
                      </div>
                    )}
                  </>
                }
                control={
                  <Toggle
                    checked={on}
                    label={label}
                    disabled={busy === id}
                    onChange={(value) => void turn(id, value)}
                  />
                }
                menu={[
                  { id: "sign-in", label: t("signIn"), icon: <Icon name="sign-in" size={16} />, onSelect: () => void signIn(id, label) },
                  { id: "sign-out", label: t("signOut"), icon: <Icon name="sign-out" size={16} />, onSelect: () => void signOut(id) },
                  { type: "separator", id: "sep" },
                  {
                    id: "delete",
                    label: t("delete"),
                    icon: <Icon name="trash" size={16} />,
                    danger: true,
                    onSelect: () =>
                      ask({
                        title: fill(t("deleteServerTitle"), { name: label }),
                        body: t("deleteServerBody"),
                        confirmLabel: t("delete"),
                        onConfirm: () => void remove(id, label),
                      }),
                  },
                ]}
                menuLabel={fill(t("extensionActions"), { name: label })}
              />
            );
          })}
        </ExtensionList>
      )}

      {rowProblem && (
        <p role="alert" className="px-1 text-[0.75rem] text-danger">
          {rowProblem}
        </p>
      )}

      {dialog}

      <Dialog
        open={adding}
        onClose={close}
        title={t("addRemoteServer")}
        description={t("remoteServerHint")}
        closeLabel={t("closeDialog")}
        actions={
          <>
            <Button variant="secondary" onClick={close}>
              {t("cancel")}
            </Button>
            <Button type="submit" form="add-remote-server" disabled={!url.trim()}>
              {t("addServer")}
            </Button>
          </>
        }
      >
        <form
          id="add-remote-server"
          className="space-y-3"
          onSubmit={(event) => {
            event.preventDefault();
            void add();
          }}
        >
          <label className="block">
            <span className="text-[0.75rem] font-medium text-text-secondary">{t("serverName")}</span>
            <input
              data-autofocus
              value={name}
              onChange={(event) => setName(event.target.value)}
              className="mt-1 h-8 w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
            />
          </label>
          <label className="block">
            <span className="text-[0.75rem] font-medium text-text-secondary">{t("serverAddress")}</span>
            <input
              value={url}
              onChange={(event) => setUrl(event.target.value)}
              placeholder="https://tools.example/mcp"
              className="mt-1 h-8 w-full rounded-sm bg-surface-base px-3 font-mono text-[0.75rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
            />
          </label>
          {problem && (
            <p role="alert" className="text-[0.75rem] text-danger">
              {problem}
            </p>
          )}
        </form>
      </Dialog>
    </div>
  );
}
