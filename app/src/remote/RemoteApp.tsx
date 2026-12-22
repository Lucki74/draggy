import { useCallback, useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/geologica/full.css";
import "@fontsource-variable/jetbrains-mono/index.css";
import "../index.css";
import { Button, EmptyState, Icon, StatusDot, Tabs } from "../ui";
import { createRemoteClient, remoteError, type RemoteApi } from "./client";
import { remoteMessages, remoteText, type RemoteLanguage } from "./messages";
import { logSwallow } from "../logger";

const SECTIONS = ["chat", "code", "projects", "models", "extensions", "terminal", "git"] as const;
type Section = (typeof SECTIONS)[number];
type Language = RemoteLanguage;

type Workspace = { id: string; name: string; rootPath?: string | null };
type Entry = { name: string; path: string; isDirectory: boolean };
type Model = { name?: string; filename: string; size?: number; architecture?: string };
type Server = { id: string; name?: string; status?: string; tools?: number; enabled?: boolean; configured?: boolean };
type Skill = { id: string; name: string; enabled: boolean };
type GitChange = { path: string; staged: boolean; unstaged: boolean };
type GitStatus = { isRepo: boolean; branch?: string | null; files?: GitChange[] };
type ChatItem = { id: string; role: string; text: string };
type FileValue = { name: string; path: string; text?: string; binary?: boolean; isImage?: boolean; isMedia?: boolean };

function language(): Language {
  const code = (navigator.language || "en").slice(0, 2);
  return code in remoteMessages ? code as Language : "en";
}

function parentPath(value: string): string {
  const parts = value.replaceAll("\\", "/").split("/");
  if (parts.length < 2) return "";
  parts.pop();
  if (parts.length === 1 && /^[A-Za-z]:$/.test(parts[0])) return `${parts[0]}/`;
  return parts.join("/");
}

function formatBytes(bytes?: number): string {
  if (bytes === undefined || !Number.isFinite(bytes)) return "";
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[unit]}`;
}

export default function RemoteApp() {
  const lang = language();
  const label = useCallback((key: string) => remoteText(lang, key), [lang]);
  const localized = useCallback((value: string) => {
    if (["notConnected", "requestFailed", "rpcTimeout", "badHandshake", "forgot", "disconnected", "offline", "errorFallback"].includes(value)) {
      return remoteText(lang, value);
    }
    return value;
  }, [lang]);
  const [section, setSection] = useState<Section>("chat");
  const [status, setStatus] = useState("connecting");
  const [working, setWorking] = useState(false);
  const [chats, setChats] = useState<ChatItem[]>([]);
  const [approvals, setApprovals] = useState<{ id: string; text: string }[]>([]);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [workspaces, setWorkspaces] = useState<Workspace[]>([]);
  const [workspace, setWorkspace] = useState("");
  const [path, setPath] = useState("");
  const [entries, setEntries] = useState<Entry[]>([]);
  const [file, setFile] = useState<FileValue | null>(null);
  const [models, setModels] = useState<Model[]>([]);
  const [engine, setEngine] = useState<{ running?: boolean } | null>(null);
  const [servers, setServers] = useState<Server[]>([]);
  const [skills, setSkills] = useState<Skill[]>([]);
  const [git, setGit] = useState<GitStatus | null>(null);
  const [diff, setDiff] = useState("");
  const [shell, setShell] = useState<string | null>(null);
  const [terminal, setTerminal] = useState("");
  const [input, setInput] = useState("");
  const [terminalInput, setTerminalInput] = useState("");
  const [commit, setCommit] = useState("");
  const client = useRef<RemoteApi | null>(null);
  const nextChatId = useRef(0);
  const activeReply = useRef<string | null>(null);
  const terminalRef = useRef<HTMLPreElement>(null);

  const updateAssistant = useCallback((reply: string, reset = false) => {
    if (reset) activeReply.current = null;
    const id = activeReply.current ?? `assistant-${++nextChatId.current}`;
    activeReply.current = id;
    setChats((items) => {
      const index = items.findLastIndex((item) => item.role === "assistant" && item.id === id);
      const next = [...items];
      if (index < 0) return [...next, { id, role: "assistant", text: reply }];
      next[index] = { ...next[index], text: reply };
      return next;
    });
  }, []);

  useEffect(() => {
    const remote = createRemoteClient({
      onOpen: () => setStatus("connected"),
      onReply: (reply) => updateAssistant(reply, true),
      onReplySnapshot: (reply) => updateAssistant(reply, false),
      onReplyStart: () => { activeReply.current = null; },
      onApproval: (approval) => setApprovals((items) => [...items, approval]),
      onNotice: (value) => setNotice(localized(value)),
    });
    client.current = remote;
    const offStatus = remote.onStatus((next, isWorking) => {
      setStatus(next);
      setWorking(isWorking);
    });
    const offMessage = remote.onMessage((message) => {
      if (message.t === "status") setWorking(Boolean(message.working));
    });
    return () => {
      offStatus();
      offMessage();
      remote.dispose();
    };
  }, [localized, updateAssistant]);

  const call = useCallback(async (channel: string, args: unknown[] = []) => {
    setError("");
    try {
      const remote = client.current;
      if (!remote) throw remoteError("notConnected");
      const result = await remote.rpc(channel, args) as { success?: boolean; error?: string } | null | undefined;
      if (result && typeof result === "object" && result.success === false) {
        throw remoteError("requestFailed");
      }
      return result;
    } catch (reason) {
      const code = reason instanceof Error && "code" in reason ? String(reason.code) : "requestFailed";
      setError(localized(code));
      throw reason;
    }
  }, [localized]);

  const loadWorkspaces = useCallback(async () => {
    const result = await call("workspace:list") as { workspaces?: Workspace[] } | null;
    const list = result?.workspaces ?? [];
    setWorkspaces(list);
    const selected = list.some((item) => item.id === workspace) ? workspace : list[0]?.id ?? "";
    setWorkspace(selected);
    return selected;
  }, [call, workspace]);

  const listFiles = useCallback(async (workspaceId: string, nextPath = "") => {
    if (!workspaceId) {
      setEntries([]);
      setPath("");
      return;
    }
    const result = await call("fs:list", [workspaceId, nextPath]) as { entries?: Entry[]; path?: string } | null;
    setEntries(result?.entries ?? []);
    if (result?.path) setPath(result.path);
  }, [call]);

  const loadModels = useCallback(async () => {
    const [statusResult, modelResult] = await Promise.all([call("gguf:status"), call("gguf:models")]);
    setEngine(statusResult as { running?: boolean } | null);
    setModels(Array.isArray(modelResult) ? modelResult as Model[] : []);
  }, [call]);

  const loadExtensions = useCallback(async (workspaceId: string) => {
    const [extensionResult, skillResult] = await Promise.all([
      call("mcp:remote"),
      call("skills:list", [workspaceId]),
    ]);
    setServers((extensionResult as { servers?: Server[] } | null)?.servers ?? []);
    setSkills((skillResult as { skills?: Skill[] } | null)?.skills ?? []);
  }, [call]);

  const loadGit = useCallback(async (workspaceId: string) => {
    if (!workspaceId) {
      setGit(null);
      return;
    }
    setGit(await call("git:status", [workspaceId]) as GitStatus | null);
    setDiff("");
  }, [call]);

  const changeSection = (next: Section) => {
    setSection(next);
    if (next === "chat") return;
    const load = async () => {
      if (next === "code" || next === "projects" || next === "extensions" || next === "terminal" || next === "git") {
        const workspaceId = await loadWorkspaces();
        if (next === "code" || next === "projects") await listFiles(workspaceId);
        if (next === "extensions") await loadExtensions(workspaceId);
        if (next === "git") await loadGit(workspaceId);
      }
      if (next === "models") await loadModels();
    };
    void load().catch((reason) => logSwallow("remote", reason, "phone panel failed to load"));
  };

  useEffect(() => {
    if (section !== "terminal" || !shell) return;
    const offData = client.current?.subscribe("shell:data", (value) => {
      const event = value as { id: string; data: string };
      if (event.id === shell) setTerminal((text) => (text + event.data).slice(-100000));
    });
    const offExit = client.current?.subscribe("shell:exit", (value) => {
      const event = value as { id: string };
      if (event.id === shell) {
        setShell(null);
        setNotice(label("terminalEnded"));
      }
    });
    return () => {
      offData?.();
      offExit?.();
    };
  }, [section, shell, label]);

  useEffect(() => {
    terminalRef.current?.scrollTo({ top: terminalRef.current.scrollHeight });
  }, [terminal]);

  const openFile = async (entry: Entry) => {
    if (entry.isDirectory) {
      await listFiles(workspace, entry.path);
      return;
    }
    const result = await call("fs:read", [workspace, entry.path]) as { text?: string; binary?: boolean; isImage?: boolean; isMedia?: boolean } | null;
    setFile({ ...entry, ...result });
  };

  const openTerminal = async () => {
    if (!workspace) return;
    const result = await call("shell:open", [workspace, { cols: 80, rows: 24 }]) as { id?: string } | null;
    if (result?.id) {
      setShell(result.id);
      setTerminal("");
    }
  };

  const closeTerminal = async () => {
    if (!shell) return;
    const id = shell;
    setShell(null);
    setTerminal("");
    await call("shell:close", [id]);
  };

  const submitChat = (event: React.FormEvent) => {
    event.preventDefault();
    const text = input.trim();
    if (!text) return;
    setChats((items) => [...items, { id: `user-${++nextChatId.current}`, role: "user", text }]);
    activeReply.current = null;
    client.current?.prompt(text, section === "code");
    setInput("");
  };

  const answer = (id: string, allow: boolean) => {
    client.current?.send({ t: "answer", id, allow });
    setApprovals((items) => items.filter((item) => item.id !== id));
  };

  // Workspace changes are made on the desktop.
  const workspaceSelect = workspace && (section === "code" || section === "projects" || section === "extensions" || section === "terminal" || section === "git")
    ? <p className="mb-3 text-xs text-text-secondary">{workspaces.find((item) => item.id === workspace)?.name || workspace}</p>
    : null;
  const chat = <Chat chats={chats} approvals={approvals} answer={answer} input={input} setInput={setInput} submit={submitChat} label={label} working={working} />;

  return (
    <div className="min-h-dvh bg-surface-canvas text-text-primary">
      <header className="sticky top-0 z-10 border-b border-rule bg-surface-base">
        <div className="mx-auto flex max-w-5xl items-center gap-3 px-4 py-3">
          <div className="flex items-center gap-2"><Icon name="sparkle" size={20} className="text-accent-ink" /><strong className="text-base tracking-tight">Draggy</strong></div>
          <div className="flex min-w-0 flex-1 items-center gap-2 text-xs text-text-secondary">
            <StatusDot status={status === "connected" || status === "working" ? "ok" : status === "error" || status === "requestFailed" ? "danger" : "idle"} />
            <span className="truncate" role="status">{label(status)}</span>
          </div>
          {working && <Button variant="ghost" size="dense" onClick={() => client.current?.stop()}>{label("stop")}</Button>}
          <Button variant="ghost" size="dense" onClick={() => { activeReply.current = null; setChats([]); setApprovals([]); client.current?.newChat(section === "code"); }}>{label("newChat")}</Button>
          <Button variant="ghost" size="dense" onClick={() => client.current?.forget()}>{label("forget")}</Button>
        </div>
        <div className="mx-auto max-w-5xl overflow-x-auto px-2">
          <Tabs label={label("projects")} value={section} onChange={changeSection} tabs={SECTIONS.map((id) => ({ id, label: label(id) }))} className="gap-4" />
        </div>
      </header>
      <main className="mx-auto max-w-5xl px-4 py-4">
        {notice && <div className="mb-3 rounded-md border border-rule bg-surface-base px-3 py-2 text-sm text-text-secondary" role="status">{notice}</div>}
        {error && <div className="mb-3 rounded-md border border-danger/30 bg-danger/10 px-3 py-2 text-sm text-danger" role="alert">{error}</div>}
        {section === "chat" && chat}
        {section === "code" && <>{workspaceSelect}{chat}</>}
        {section === "projects" && <Projects entries={entries} path={path} workspace={workspace} workspaceSelect={workspaceSelect} openFile={openFile} file={file} setFile={setFile} listFiles={listFiles} call={call} label={label} />}
        {section === "models" && <Models engine={engine} models={models} loadModels={loadModels} call={call} label={label} />}
        {section === "extensions" && <Extensions servers={servers} skills={skills} loadExtensions={loadExtensions} call={call} label={label} workspace={workspace} workspaceSelect={workspaceSelect} />}
        {section === "terminal" && <Terminal workspace={workspace} workspaceSelect={workspaceSelect} shell={shell} terminal={terminal} terminalRef={terminalRef} terminalInput={terminalInput} setTerminalInput={setTerminalInput} openTerminal={openTerminal} closeTerminal={closeTerminal} call={call} label={label} />}
        {section === "git" && <GitPanel workspace={workspace} workspaceSelect={workspaceSelect} git={git} loadGit={loadGit} diff={diff} setDiff={setDiff} commit={commit} setCommit={setCommit} call={call} label={label} />}
      </main>
    </div>
  );
}

function Chat({ chats, approvals, answer, input, setInput, submit, label, working }: {
  chats: ChatItem[];
  approvals: { id: string; text: string }[];
  answer: (id: string, allow: boolean) => void;
  input: string;
  setInput: (value: string) => void;
  submit: (event: React.FormEvent) => void;
  label: (key: string) => string;
  working: boolean;
}) {
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => { end.current?.scrollIntoView({ block: "end" }); }, [chats]);
  return <section aria-label={label("chat")} className="flex min-h-[60dvh] flex-col">
    <div className="flex-1 space-y-3 py-2">
      {chats.length === 0 && <EmptyState message={label("ask")} />}
      {chats.map((chat) => <div key={chat.id} className={`max-w-[90%] rounded-md px-3 py-2 text-sm leading-relaxed ${chat.role === "user" ? "ms-auto bg-accent-soft text-text-primary" : "border border-rule bg-surface-base"}`}>{chat.text}</div>)}
      {approvals.map((approval) => <div key={approval.id} className="rounded-md border border-rule bg-surface-base p-3">
        <p className="whitespace-pre-wrap text-sm">{approval.text}</p>
        <div className="mt-3 flex gap-2"><Button size="dense" onClick={() => answer(approval.id, true)}>{label("allow")}</Button><Button variant="secondary" size="dense" onClick={() => answer(approval.id, false)}>{label("deny")}</Button></div>
      </div>)}
      <div ref={end} />
    </div>
    <form onSubmit={submit} className="sticky bottom-0 flex gap-2 border-t border-rule bg-surface-base py-3">
      <textarea aria-label={label("request")} value={input} onChange={(event) => setInput(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter" && !event.shiftKey) { event.preventDefault(); event.currentTarget.form?.requestSubmit(); } }} rows={2} placeholder={label("ask")} className="min-h-12 flex-1 resize-none rounded-md border border-rule-control bg-surface-base px-3 py-2 text-base text-text-primary outline-none focus:ring-2 focus:ring-focus" />
      <Button type="submit" disabled={!input.trim() || working}>{label("send")}</Button>
    </form>
  </section>;
}

// The desktop assigns one workspace per phone.
function Projects({ entries, path, workspace, workspaceSelect, openFile, file, setFile, listFiles, call, label }: {
  entries: Entry[];
  path: string;
  workspace: string;
  workspaceSelect: React.ReactNode;
  openFile: (entry: Entry) => Promise<void>;
  file: FileValue | null;
  setFile: (file: null) => void;
  listFiles: (workspaceId: string, path?: string) => Promise<void>;
  call: (channel: string, args?: unknown[]) => Promise<unknown>;
  label: (key: string) => string;
}) {
  if (!workspace) return <EmptyState message={label("noProjects")} />;
  if (file) return <section className="space-y-3">
    <Button variant="ghost" size="dense" onClick={() => setFile(null)}>{label("back")}</Button>
    <h1 className="text-lg font-semibold">{file.name}</h1>
    {file.binary || file.isImage || file.isMedia ? <p className="text-sm text-text-secondary">{label("binary")}</p> : <Editor key={file.path} file={file} workspace={workspace} call={call} label={label} />}
  </section>;
  return <section className="space-y-3">
    {workspaceSelect}
    <div className="flex items-center justify-between"><h1 className="text-lg font-semibold">{label("projectFiles")}</h1><Button variant="secondary" size="dense" onClick={() => void listFiles(workspace, path).catch((reason) => logSwallow("remote", reason, "phone refresh failed"))}>{label("refresh")}</Button></div>
    <div className="overflow-hidden rounded-md border border-rule bg-surface-base">
      {path && <button type="button" className="block w-full border-b border-rule px-3 py-2 text-start font-mono text-sm" onClick={() => { const parent = parentPath(path); if (parent) void listFiles(workspace, parent).catch((reason) => logSwallow("remote", reason, "phone navigation failed")); }}>..</button>}
      {entries.length === 0 && <p className="p-4 text-sm text-text-secondary">{label("noFiles")}</p>}
      {entries.map((entry) => <button type="button" key={entry.path} className="block w-full border-b border-rule px-3 py-2 text-start font-mono text-sm last:border-b-0 hover:bg-surface-raised" onClick={() => { void openFile(entry).catch((reason) => logSwallow("remote", reason, "phone file failed to open")); }}>{entry.isDirectory ? `${entry.name}/` : entry.name}</button>)}
    </div>
  </section>;
}

function Editor({ file, workspace, call, label }: { file: FileValue; workspace: string; call: (channel: string, args?: unknown[]) => Promise<unknown>; label: (key: string) => string }) {
  const [text, setText] = useState(file.text ?? "");
  const [saved, setSaved] = useState(false);
  return <div className="space-y-3"><textarea aria-label={file.path} value={text} onChange={(event) => { setText(event.target.value); setSaved(false); }} className="min-h-[45dvh] w-full resize-y rounded-md border border-rule-control bg-surface-base p-3 font-mono text-sm" /><div className="flex items-center gap-2"><Button onClick={() => { void call("fs:write", [workspace, file.path, text]).then(() => setSaved(true)).catch((reason) => logSwallow("remote", reason, "phone save failed")); }}>{label("save")}</Button>{saved && <span className="text-sm text-ok">{label("saved")}</span>}</div></div>;
}

function Models({ engine, models, loadModels, call, label }: { engine: { running?: boolean } | null; models: Model[]; loadModels: () => Promise<void>; call: (channel: string, args?: unknown[]) => Promise<unknown>; label: (key: string) => string }) {
  return <section className="space-y-4">
    <div className="flex items-center justify-between"><div><h1 className="text-lg font-semibold">{label("models")}</h1><p className="text-sm text-text-secondary">{label("engine")}: {engine?.running ? label("running") : label("stopped")}</p></div><Button variant="secondary" size="dense" onClick={() => void loadModels().catch((reason) => logSwallow("remote", reason, "phone models failed to load"))}>{label("refresh")}</Button></div>
    <Button disabled={!engine?.running && models.length === 0} onClick={() => { const action = engine?.running ? "gguf:stop" : "gguf:start"; const args = engine?.running ? [] : [{ modelPath: models[0]?.filename ?? "" }]; void call(action, args).then(loadModels).catch((reason) => logSwallow("remote", reason, "phone model action failed")); }}>{engine?.running ? label("stop") : label("start")}</Button>
    {models.length === 0 ? <EmptyState message={label("noModels")} /> : <div className="grid gap-3 sm:grid-cols-2">{models.map((model) => <article key={model.filename} className="rounded-md border border-rule bg-surface-base p-3"><strong className="block break-words text-sm">{model.name || model.filename}</strong><p className="mt-1 text-xs text-text-secondary">{formatBytes(model.size)} {model.architecture}</p><Button variant="danger" size="dense" className="mt-3" onClick={() => void call("gguf:delete", [model.filename]).then(loadModels).catch((reason) => logSwallow("remote", reason, "phone model delete failed"))}>{label("deleteModel")}</Button></article>)}</div>}
  </section>;
}

function Extensions({ servers, skills, loadExtensions, call, label, workspace, workspaceSelect }: { servers: Server[]; skills: Skill[]; loadExtensions: (workspaceId: string) => Promise<void>; call: (channel: string, args?: unknown[]) => Promise<unknown>; label: (key: string) => string; workspace: string; workspaceSelect: React.ReactNode }) {
  const [skill, setSkill] = useState<{ name: string; body?: string } | null>(null);
  if (skill) return <section className="space-y-3"><Button variant="ghost" size="dense" onClick={() => setSkill(null)}>{label("back")}</Button><h1 className="text-lg font-semibold">{skill.name}</h1><pre className="whitespace-pre-wrap rounded-md border border-rule bg-surface-base p-3 font-mono text-sm">{skill.body}</pre></section>;
  return <section className="space-y-5">
    {workspaceSelect}
    <div><h1 className="text-lg font-semibold">{label("extensionServers")}</h1>{servers.length === 0 ? <EmptyState message={label("noExtensions")} /> : <div className="mt-3 grid gap-3 sm:grid-cols-2">{servers.map((server) => <article key={server.id} className="rounded-md border border-rule bg-surface-base p-3"><strong>{server.name || server.id}</strong><p className="text-xs text-text-secondary">{server.status || (server.enabled ? label("enabled") : label("disabled"))} · {server.tools ?? 0} {label("tools")}</p>{server.configured && <Button variant="secondary" size="dense" className="mt-3" onClick={() => void call(server.status === "ready" ? "mcp:stop" : "mcp:start", [server.id]).then(() => loadExtensions(workspace)).catch((reason) => logSwallow("remote", reason, "phone extension action failed"))}>{server.status === "ready" ? label("stopServer") : label("startServer")}</Button>}</article>)}</div>}</div>
    <div><h1 className="text-lg font-semibold">{label("skills")}</h1>{skills.length === 0 ? <EmptyState message={label("noSkills")} /> : <div className="mt-3 grid gap-3 sm:grid-cols-2">{skills.map((item) => <article key={item.id} className="rounded-md border border-rule bg-surface-base p-3"><strong>{item.name}</strong><p className="text-xs text-text-secondary">{item.enabled ? label("enabled") : label("disabled")}</p><Button variant="secondary" size="dense" className="mt-3" onClick={() => void call("skills:read", [workspace, item.id]).then((result) => setSkill((result as { skill?: { name: string; body?: string } } | null)?.skill ?? null)).catch((reason) => logSwallow("remote", reason, "phone skill failed to read"))}>{label("readSkill")}</Button></article>)}</div>}</div>
  </section>;
}

function Terminal({ workspace, workspaceSelect, shell, terminal, terminalRef, terminalInput, setTerminalInput, openTerminal, closeTerminal, call, label }: {
  workspace: string;
  workspaceSelect: React.ReactNode;
  shell: string | null;
  terminal: string;
  terminalRef: React.RefObject<HTMLPreElement | null>;
  terminalInput: string;
  setTerminalInput: (value: string) => void;
  openTerminal: () => Promise<void>;
  closeTerminal: () => Promise<void>;
  call: (channel: string, args?: unknown[]) => Promise<unknown>;
  label: (key: string) => string;
}) {
  return <section className="space-y-3">
    <div className="flex items-center justify-between"><h1 className="text-lg font-semibold">{label("terminal")}</h1><Button onClick={() => void openTerminal().catch((reason) => logSwallow("remote", reason, "phone terminal failed to open"))} disabled={!workspace || Boolean(shell)}>{label("newTerminal")}</Button></div>
    {workspaceSelect}
    {!workspace ? <EmptyState message={label("noWorkspace")} /> : !shell ? <EmptyState message={label("noTerminal")} /> : <>
      <pre ref={terminalRef} className="h-[45dvh] overflow-auto whitespace-pre-wrap rounded-md bg-[#11151c] p-3 font-mono text-xs text-[#e8edf5]">{terminal}</pre>
      <form className="flex gap-2" onSubmit={(event) => { event.preventDefault(); if (!terminalInput || !shell) return; const value = terminalInput; setTerminalInput(""); void call("shell:write", [shell, `${value}\n`]).catch((reason) => logSwallow("remote", reason, "phone terminal input failed")); }}><input aria-label={label("terminalInput")} value={terminalInput} onChange={(event) => setTerminalInput(event.target.value)} autoComplete="off" className="h-10 flex-1 rounded-md border border-rule-control bg-surface-base px-3 font-mono text-sm" /><Button type="submit">{label("send")}</Button></form>
      <Button variant="secondary" size="dense" onClick={() => void closeTerminal().catch((reason) => logSwallow("remote", reason, "phone terminal failed to close"))}>{label("close")}</Button>
    </>}
  </section>;
}

function GitPanel({ workspace, workspaceSelect, git, loadGit, diff, setDiff, commit, setCommit, call, label }: {
  workspace: string;
  workspaceSelect: React.ReactNode;
  git: GitStatus | null;
  loadGit: (workspaceId: string) => Promise<void>;
  diff: string;
  setDiff: (text: string) => void;
  commit: string;
  setCommit: (text: string) => void;
  call: (channel: string, args?: unknown[]) => Promise<unknown>;
  label: (key: string) => string;
}) {
  if (!workspace) return <EmptyState message={label("noWorkspace")} />;
  return <section className="space-y-4">
    <div className="flex items-center justify-between"><h1 className="text-lg font-semibold">Git</h1><Button variant="secondary" size="dense" onClick={() => void loadGit(workspace).catch((reason) => logSwallow("remote", reason, "phone git failed to load"))}>{label("refresh")}</Button></div>
    {workspaceSelect}
    {!git?.isRepo ? <EmptyState message={label("noGit")} /> : <>
      <p className="text-sm text-text-secondary">{label("branch")}: {git.branch || "—"}</p>
      {!git.files?.length && <EmptyState message={label("noChanges")} />}
      <div className="space-y-2">{git.files?.map((change) => <div key={change.path} className="flex flex-wrap items-center gap-2 rounded-md border border-rule bg-surface-base p-2"><span className="min-w-40 flex-1 break-all font-mono text-xs">{change.path}</span>{change.staged ? <Button variant="secondary" size="dense" onClick={() => void call("git:unstage", [workspace, [change.path]]).then(() => loadGit(workspace)).catch((reason) => logSwallow("remote", reason, "phone unstage failed"))}>{label("unstage")}</Button> : <Button variant="secondary" size="dense" onClick={() => void call("git:stage", [workspace, [change.path]]).then(() => loadGit(workspace)).catch((reason) => logSwallow("remote", reason, "phone stage failed"))}>{label("stage")}</Button>}</div>)}</div>
      <Button variant="secondary" size="dense" onClick={() => void call("git:diff", [workspace, ".", false, true, false]).then((result) => setDiff((result as { diff?: string } | null)?.diff ?? "")).catch((reason) => logSwallow("remote", reason, "phone diff failed"))}>{label("diff")}</Button>
      {diff && <pre className="max-h-96 overflow-auto whitespace-pre-wrap rounded-md border border-rule bg-surface-base p-3 font-mono text-xs">{diff}</pre>}
      <form className="flex gap-2" onSubmit={(event) => { event.preventDefault(); if (!commit) return; void call("git:commit", [workspace, commit]).then(() => { setCommit(""); return loadGit(workspace); }).catch((reason) => logSwallow("remote", reason, "phone commit failed")); }}><input required value={commit} onChange={(event) => setCommit(event.target.value)} placeholder={label("commitMessage")} className="h-10 min-w-0 flex-1 rounded-md border border-rule-control bg-surface-base px-3 text-sm" /><Button type="submit">{label("commit")}</Button></form>
    </>}
  </section>;
}

const root = document.getElementById("root");
if (root) createRoot(root).render(<RemoteApp />);
