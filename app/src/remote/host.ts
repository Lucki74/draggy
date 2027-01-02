import { allowedEfforts } from "../ai/effort";
import { isRemote, levelPicked, listAllModels, unsettledCapabilities } from "../ai/providers";
import { pickedEffort } from "../app/useChatGeneration";
import { allSteps } from "../agent/allSteps";
import { rulesFor } from "../agent/permissionRules";
import { shownSlot } from "../agent/turnHistory";
import { isChatProject, isProject, modeOf, patchForMode, settingsForMode, type AppMode } from "../app/modes";
import type { SmartState } from "../app/riskModel";
import { environmentFor } from "../app/useBackgroundChats";
import type { AgentRuns } from "../app/useAgentRuns";
import type { SessionStore } from "../app/useSessions";
import { narrowPermission } from "../chat/agentPolicy";
import { forceCapability, installedModelDisplayNames, listInstalledModels, missingForced } from "../llama";
import { swallowed } from "../logger";
import type { ToolEnvironment } from "../tools/registry";
import type {
  AppSettings,
  Attachment,
  ChatSession,
  Message,
  GitChange,
  MessageVersion,
  PermissionMode,
  RemoteCall,
  SearchStep,
  UserReply,
  Workspace,
} from "../types";
import { generateId } from "../utils";
import { permissionModeOf, resolveSettings, workspaceIdOf } from "../workspaces";
import { deltaBetween, type Delta } from "./delta";
import type {
  ChatStatus,
  RemoteApi,
  RemoteCallName,
  RemoteChatPatch,
  RemoteChatSummary,
  RemoteEvents,
  RemoteExtension,
  RemoteModelGroup,
  RemoteState,
} from "./protocol";

const LISTED_CHATS = 200;
const TERMINALS_PER_DEVICE = 4;
const PUSH_WAIT_MS = 120;
/** A chat this big is sent less often, so a long reply does not flood a phone on mobile data. */
const HEAVY_PATCH = 200_000;
const HEAVY_WAIT_MS = 1000;
const LONGEST_TEXT = 40_000;
const LONGEST_FILE = 400_000;
const PERMISSION_MODES: PermissionMode[] = ["plan", "ask", "acceptEdits", "smart", "turbo", "auto"];

export interface HostDeps {
  store: Pick<SessionStore, "sessions" | "getSession" | "updateSession" | "deleteSession"> & Partial<Pick<SessionStore, "loadChat" | "holdChat">>;
  runs: Pick<
    AgentRuns,
    | "running"
    | "queues"
    | "send"
    | "enqueue"
    | "removeQueued"
    | "stop"
    | "forget"
    | "regenerate"
    | "continueGeneration"
    | "switchVersion"
    | "editMessage"
    | "answerApproval"
    | "answerQuestion"
    | "setChatContext"
  > & Partial<Pick<AgentRuns, "getQueues" | "setProjectMode" | "keepDevices" | "isRunning">>;
  /** The chat workspace first, then the projects. */
  workspaces: Workspace[];
  setPermissionMode: (workspaceId: string, mode: PermissionMode) => void;
  environment: ToolEnvironment;
  /** The workspaces with documents to search. */
  indexedWorkspaces: string[];
  settings: AppSettings;
  /** The saved settings cannot be read, so no call is answered. */
  settingsUnread: boolean;
  commandsOutside: boolean;
  smart: SmartState;
  updateSettings: (patch: Partial<AppSettings>) => void;
  /** The chat side's model, which the app keeps apart from the settings. */
  model: string;
  selectChatModel: (model: string) => void;
}

interface Device {
  chatId: string | null;
  /** Lets the open chat's messages leave memory again. */
  release?: () => void;
  /** Terminals asked for whose shell has not started yet. */
  opening: number;
  /** The messages the device holds, by reference, so only the changed ones are sent. */
  sent: Map<string, SentMessage>;
  sentMeta: string;
  sentOrder: string;
  /** Whether the interface it runs takes deltas, which it says when it opens a chat. */
  deltas: boolean;
  /** The last patch it was sent of the open chat, or null before the first. */
  revision: number | null;
  terminals: Set<string>;
}

interface SentMessage {
  source: Message;
  /** What the device was given of it, kept only to work out the next delta. */
  shown?: Message;
}

type Arguments = Record<string, unknown>;
type Handlers = { [Name in RemoteCallName]: (device: Device, args: Arguments, deviceId: string) => Promise<RemoteApi[Name]["result"]> };

/** A refusal the device may read. Any other error reaches it as "failed", with nothing about this computer. */
export class RemoteRefusal extends Error {}

function text(args: Arguments, key: string, longest = 1000): string {
  const value = args[key];
  if (typeof value !== "string" || value.length > longest) throw new RemoteRefusal("invalid");
  return value;
}

function whole(args: Arguments, key: string, most: number): number {
  const value = args[key];
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0 || value > most) throw new RemoteRefusal("invalid");
  return value;
}

function positionIn(session: ChatSession, args: Arguments): number {
  const id = text(args, "messageId");
  const index = session.messages.findIndex((one) => one.id === id);
  if (index < 0) throw new RemoteRefusal("not_found");
  return index;
}

function flag(args: Arguments, key: string): boolean {
  const value = args[key];
  if (typeof value !== "boolean") throw new RemoteRefusal("invalid");
  return value;
}

function oneOf<Choice extends string>(args: Arguments, key: string, choices: readonly Choice[]): Choice {
  const value = args[key];
  if (!choices.includes(value as Choice)) throw new RemoteRefusal("invalid");
  return value as Choice;
}

function attachmentsOf(args: Arguments): Attachment[] {
  const list = args.attachments;
  if (!Array.isArray(list) || list.length > 10) throw new RemoteRefusal("invalid");
  return list.map((item: Arguments) => ({
    name: text(item ?? {}, "name", 255),
    type: text(item ?? {}, "type", 255),
    content: text(item ?? {}, "content", 24_000_000),
  }));
}

function textsOf(value: unknown, most: number): string[] {
  if (!Array.isArray(value) || value.length > most || value.some((item) => typeof item !== "string" || item.length > 4096))
    throw new RemoteRefusal("invalid");
  return value as string[];
}

function replyOf(args: Arguments): UserReply | null {
  if (args.reply === null) return null;
  const answer = (value: unknown) => {
    if (typeof value !== "object" || value === null) throw new RemoteRefusal("invalid");
    const fields = value as Arguments;
    return { choices: textsOf(fields.choices, 20), text: text(fields, "text", LONGEST_TEXT) };
  };
  const more = (args.reply as Arguments | undefined)?.more;
  if (more === undefined) return answer(args.reply);
  if (!Array.isArray(more) || more.length > 10) throw new RemoteRefusal("invalid");
  return { ...answer(args.reply), more: more.map(answer) };
}

/** Long tool output is cut: a phone shows a card about it, and the whole of it stays on this computer. */
function cut(value: unknown): unknown {
  if (typeof value === "string")
    return value.length > LONGEST_TEXT && !value.startsWith("data:") ? `${value.slice(0, LONGEST_TEXT)}…` : value;
  if (Array.isArray(value)) return value.map(cut);
  if (typeof value !== "object" || value === null) return value;
  return Object.fromEntries(Object.entries(value).map(([key, inner]) => [key, cut(inner)]));
}

/** What a device shows of a message or a version, without what only the model or a provider needs back. */
function shownPart<Part extends Message | MessageVersion>(part: Part): Part {
  const shown = {
    ...part,
    steps: part.steps && (cut(part.steps) as SearchStep[]),
    attachments: part.attachments?.map((one) => (one.content.startsWith("data:image/") ? one : { ...one, content: "" })),
  };
  delete shown.provider_state;
  delete shown.toolResults;
  delete shown.startContext;
  delete shown.tail;
  return shown;
}

export function projectMessage(message: Message): Message {
  const { skillDraft: _draft, ...shown } = shownPart(message);
  const slot = shownSlot(message);
  // Only the count and the shown version matter on a device: switching asks this computer for the other one.
  return { ...shown, versions: message.versions?.map((version, at) => (at === slot ? shownPart(version) : { content: "" })) };
}

/** Git is given at most this many files at once, and leaves out the rest without saying so. */
const GIT_FILES = 300;
/** The shell drops a write over 64 KB, and one character takes up to three bytes. */
const SHELL_WRITE = 20_000;

const batches = (paths: string[]) =>
  Array.from({ length: Math.ceil(paths.length / GIT_FILES) }, (_, at) => paths.slice(at * GIT_FILES, (at + 1) * GIT_FILES));

const waitsForPerson = (step: SearchStep) =>
  (step.type === "approval" && step.approval && !step.answer) || ((step.type === "question" || step.type === "research_plan") && step.question && !step.reply);

export function chatStatus(session: ChatSession, running: boolean): ChatStatus {
  const last = session.messages.at(-1);
  if (running) return allSteps(last?.steps).some(waitsForPerson) ? "waiting" : "running";
  // A chat on disk has no messages here, only what was listed with it.
  return (session.unloaded ? session.failed : last?.failed) ? "failed" : "done";
}

/** Answers a paired device's requests against the running app, so both screens drive the same chats. */
export function createRemoteHost(deps: () => HostDeps) {
  const api = window.draggy;
  const devices = new Map<string, Device>();
  /** Fallback ownership for runtimes without `keepDevices` (such as async Rust IPC or minimal mocks). */
  const owners = new Map<string, { runningBy: string | null; queued: { id?: string; content: string; deviceId: string }[] }>();
  const placed = new Set<string>();
  /** How many messages in each chat still wait for it to be read before their turn can start. */
  const reading = new Map<string, number>();
  /** The changes last sent for each project. A diff needs them, and asking git again for each file is slow. */
  const changesOf = new Map<string, GitChange[]>();
  let timer: ReturnType<typeof setTimeout> | null = null;
  let wait = PUSH_WAIT_MS;
  let sentState = "";
  let sentChats = "";
  let pairedNow: string[] | null = null;
  /** Shared by every device and chat, so a number never names two patches. */
  let lastRevision = 0;

  function push<Name extends keyof RemoteEvents>(deviceId: string, name: Name, value: RemoteEvents[Name]) {
    void api?.remote.push({ deviceId, name, value }).catch(swallowed("remote", "a device left while it was being told"));
  }

  const workspaceOf = (session: ChatSession) => deps().workspaces.find((one) => one.id === workspaceIdOf(session));

  /** Where a device lists a chat. It knows Chat and the folder projects, so a chat of a project in Chat counts as Chat's. */
  const listedIn = (session: ChatSession) => {
    const workspace = workspaceOf(session);
    return isChatProject(workspace) ? deps().workspaces[0].id : workspaceIdOf(session);
  };

  function workspaceNamed(args: Arguments): Workspace {
    const id = text(args, "workspaceId");
    const workspace = deps().workspaces.find((one) => one.id === id);
    if (!workspace) throw new RemoteRefusal("not_found");
    return workspace;
  }

  /** Files, git and terminals exist only in a project's folder. */
  function projectNamed(args: Arguments): Workspace {
    const workspace = workspaceNamed(args);
    if (!isProject(workspace)) throw new RemoteRefusal("not_found");
    return workspace;
  }

  function chatNamed(args: Arguments): { chatId: string; session: ChatSession; workspace: Workspace } {
    const session = deps().store.getSession(text(args, "chatId"));
    const workspace = session && workspaceOf(session);
    if (!session || session.temporary || !workspace) throw new RemoteRefusal("not_found");
    return { chatId: session.id, session, workspace };
  }

  /** A chat may still be on disk, and what a device asks of it needs its messages. */
  async function readChat(chatId: string, deviceId: string) {
    if (!deps().store.getSession(chatId)?.unloaded) return;
    const before = pairedNow;
    if (!(await deps().store.loadChat?.(chatId))) throw new RemoteRefusal("not_read");
    if (pairedNow !== before && !pairedNow?.includes(deviceId)) throw new RemoteRefusal("offline");
  }

  /** The chat a device has open stays in memory, so that its changes reach the device. */
  function watch(device: Device, chatId: string | null) {
    device.release?.();
    device.release = chatId ? deps().store.holdChat?.(chatId) : undefined;
    device.chatId = chatId;
    forgetSent(device);
  }

  /** The next patch holds the whole chat again. */
  function forgetSent(device: Device) {
    device.sent = new Map();
    device.sentMeta = "";
    device.sentOrder = "";
    device.revision = null;
  }

  /** The pending step a device answers, looked for only in the chats it can see. */
  function pendingStep(matches: (step: SearchStep) => boolean) {
    return deps().store.sessions.some(
      (session) => !session.temporary && workspaceOf(session) && allSteps(session.messages.at(-1)?.steps).some((step) => waitsForPerson(step) && matches(step)),
    );
  }

  const composerOf = (mode: AppMode) => {
    const { settings, model } = deps();
    const own = settingsForMode(settings, mode);
    return { model: mode === "chat" ? model : own.modelName || model, effort: own.effort, webMode: own.webMode };
  };

  function stateNow(): RemoteState {
    const { settings, workspaces } = deps();
    return {
      language: settings.language,
      showMetrics: settings.showMetrics,
      allowMaxInChat: settings.allowMaxInChat,
      defaultWorkspaceId: workspaces[0].id,
      chatPermissionMode: narrowPermission("turbo", permissionModeOf(workspaces[0])),
      commandsOutside: deps().commandsOutside,
      smart: deps().smart,
      projects: workspaces
        .filter(isProject)
        .map((one) => ({ id: one.id, name: one.name, permissionMode: permissionModeOf(one) })),
      composer: { chat: composerOf("chat"), code: composerOf("code") },
    };
  }

  function chatsNow(): RemoteChatSummary[] {
    const { store, runs } = deps();
    return store.sessions
      .filter((session) => !session.temporary && workspaceOf(session))
      .sort((left, right) => right.updatedAt - left.updatedAt)
      .slice(0, LISTED_CHATS)
      .map((session) => ({
        id: session.id,
        title: session.title,
        workspaceId: listedIn(session),
        updatedAt: session.updatedAt,
        status: chatStatus(session, runs.running.includes(session.id)),
        unread: Boolean(session.unread),
        pinned: Boolean(session.pinned),
      }));
  }

  /** What the device lacks of its open chat, or null when it is up to date. */
  function patchFor(device: Device, session: ChatSession): RemoteChatPatch | null {
    const { runs } = deps();
    const chat = {
      id: session.id,
      title: session.title,
      workspaceId: listedIn(session),
      updatedAt: session.updatedAt,
      running: runs.running.includes(session.id),
      outOfContext: Boolean(session.isOutOfContext),
      queue: (runs.queues[session.id] ?? []).map(({ id, content, typedText }) => ({ id, content: typedText ?? content })),
    };
    const shown = session.messages.filter((message) => message.role !== "system");
    const order = shown.map((message) => message.id);
    const changed = shown.filter((message) => device.sent.get(message.id)?.source !== message);
    const meta = JSON.stringify([chat, order]);
    if (!changed.length && meta === device.sentMeta) return null;
    const metaChanged = meta !== device.sentMeta;
    device.sentMeta = meta;
    if (!device.deltas) {
      device.sent = new Map(shown.map((message) => [message.id, { source: message }]));
      return { chat, order, messages: changed.map(projectMessage) };
    }

    const messages: Message[] = [];
    const deltas: [string, Delta][] = [];
    const sent = new Map<string, SentMessage>();
    for (const message of shown) {
      const held = device.sent.get(message.id);
      if (held?.source === message) {
        sent.set(message.id, held);
        continue;
      }
      const next = projectMessage(message);
      sent.set(message.id, { source: message, shown: next });
      const delta = held && deltaBetween(held.shown, next);
      if (!held) messages.push(next);
      else if (delta) deltas.push([message.id, delta]);
    }
    device.sent = sent;
    // A change to what only this computer keeps, such as raw tool results, is nothing to the device.
    if (!metaChanged && !messages.length && !deltas.length) return null;

    const patch: RemoteChatPatch = { chat, messages, revision: ++lastRevision };
    if (deltas.length) patch.deltas = deltas;
    if (device.revision !== null) patch.base = device.revision;
    const orderText = JSON.stringify(order);
    if (orderText !== device.sentOrder) patch.order = order;
    device.sentOrder = orderText;
    device.revision = lastRevision;
    return patch;
  }

  const liveQueues = (chatId: string) => (deps().runs.getQueues?.() ?? deps().runs.queues)[chatId] ?? [];

  function ownerOf(chatId: string) {
    let owner = owners.get(chatId);
    if (!owner) {
      owner = { runningBy: null, queued: [] };
      owners.set(chatId, owner);
    }
    return owner;
  }

  function settleChat(chatId: string) {
    const owner = owners.get(chatId);
    if (owner?.runningBy || liveQueues(chatId).length) return;
    owners.delete(chatId);
    if (placed.delete(chatId)) deps().runs.setChatContext(chatId, null);
  }

  /** Waits for a send into a chat on disk, and takes back what was set up for one that never started. */
  async function startedAfterRead(chatId: string, started: unknown, waiting: { content: string; deviceId: string } | null) {
    reading.set(chatId, (reading.get(chatId) ?? 0) + 1);
    let refusal: string | null = null;
    try {
      if (!(await deps().store.loadChat?.(chatId))) refusal = "not_read";
      else if ((await started) === false) refusal = "stopped";
    } finally {
      const left = reading.get(chatId)! - 1;
      if (left) reading.set(chatId, left);
      else reading.delete(chatId);
    }
    if (!refusal) return;
    const owner = owners.get(chatId);
    if (owner && waiting) owner.queued = owner.queued.filter((item) => item !== waiting);
    // A message sent after this one may still start, and it needs the context.
    if (!reading.has(chatId) && !deps().runs.isRunning?.(chatId)) {
      if (owner) owner.runningBy = null;
      settleChat(chatId);
    }
    throw new RemoteRefusal(refusal);
  }

  /** Where a chat a device drives runs: its own project, live permission and model, whatever this screen shows. */
  function placeChat(chatId: string, workspace: Workspace, startingBy: string | null): boolean {
    const { environment, indexedWorkspaces, runs, settings } = deps();
    // A routine at work keeps the limits it was started with.
    if (settings.routines.some((one) => one.lastChatId === chatId && one.lastStatus === "running")) return false;
    const code = isProject(workspace);
    const mode = modeOf(workspace);
    const own = resolveSettings(settingsForMode(settings, mode), workspace);
    const tracked = !runs.keepDevices;
    runs.setChatContext(chatId, {
      workspaceId: workspace.id,
      environment: { ...environmentFor(environment, workspace, code, settings.libraryEnabled && indexedWorkspaces.includes(workspace.id)), webMode: own.webMode, drawingScripts: false },
      getPermission: () => {
        const currentDeps = deps();
        const current = currentDeps.workspaces.find((one) => one.id === workspace.id) ?? workspace;
        const currentMode = permissionModeOf(current);
        return {
          mode: code ? currentMode : narrowPermission("turbo", currentMode),
          grants: current.grants,
          rules: rulesFor(currentDeps.settings.permissionRules, current, currentDeps.workspaces),
        };
      },
      model: composerOf(mode).model || null,
      settings: own,
      onQueueCleared: (clearedChat) => {
        if (!tracked && placed.delete(clearedChat)) deps().runs.setChatContext(clearedChat, null);
      },
      onEnded: (endedChat, outcome) => {
        if (outcome.continuing) return;
        if (!tracked) {
          if (!liveQueues(endedChat).length) {
            if (placed.delete(endedChat)) deps().runs.setChatContext(endedChat, null);
          }
          return;
        }
        const owner = owners.get(endedChat);
        const queued = liveQueues(endedChat);
        if (!outcome.aborted && !outcome.failed && queued.length) {
          const next = queued[0];
          const at = owner?.queued.findIndex((item) => item.id === next.id) ?? -1;
          const promoted = at >= 0 ? owner!.queued.splice(at, 1)[0].deviceId : (owner?.queued.shift()?.deviceId ?? null);
          if (owner) owner.runningBy = promoted;
          else if (promoted) ownerOf(endedChat).runningBy = promoted;
          if (!promoted && !owner?.queued.length) {
            owners.delete(endedChat);
            if (placed.delete(endedChat)) deps().runs.setChatContext(endedChat, null);
          }
          return;
        }
        if (owner) owner.runningBy = null;
        settleChat(endedChat);
      },
    });
    placed.add(chatId);
    if (tracked && startingBy) ownerOf(chatId).runningBy = startingBy;
    return true;
  }

  function needModel(workspace: Workspace) {
    if (!composerOf(modeOf(workspace)).model) throw new RemoteRefusal("no_model");
  }

  /** A turn that rewrites the conversation cannot start while another one is writing it. */
  function rerun(deviceId: string, args: Arguments, prepare: (session: ChatSession) => () => void) {
    const { chatId, session, workspace } = chatNamed(args);
    if (deps().runs.running.includes(chatId)) throw new RemoteRefusal("busy");
    needModel(workspace);
    const start = prepare(session);
    placeChat(chatId, workspace, deviceId);
    start();
  }

  function ownTerminal(device: Device, args: Arguments): string {
    const id = text(args, "terminalId");
    if (!device.terminals.has(id)) throw new RemoteRefusal("not_found");
    return id;
  }

  function closeTerminals(device: Device, deviceId?: string) {
    for (const id of device.terminals) {
      void api?.shell.close(id).catch(swallowed("remote", "the shell had already ended"));
      if (deviceId) push(deviceId, "terminal", { terminalId: id, exitCode: 0 });
    }
    device.terminals.clear();
  }

  /** A git or file error is about the project the person is looking at, so its words are theirs to read. */
  function checked<Answer extends { success: boolean; error?: string }>(answer: Answer | undefined): Answer {
    if (!answer?.success) throw new RemoteRefusal(answer?.error || "failed");
    return answer;
  }

  async function extensions(failures: Record<string, string> = {}): Promise<RemoteExtension[]> {
    const [catalogue, config, enabled, skills] = await Promise.all([
      api?.mcp.catalogue(),
      api?.mcp.config(),
      api?.mcp.enabled(),
      api?.skills.list(deps().workspaces[0].id),
    ]);
    // A list that could not be read is not an empty one.
    checked(config);
    const on = new Set(checked(enabled).ids ?? []);
    const running = (await api?.mcp.running())?.servers ?? [];
    return [
      // One that was never set up needs keys or a sign-in, which only this computer may enter.
      ...(catalogue?.servers ?? [])
        .filter((server) => on.has(server.id) || config?.config[server.id])
        .map((server) => ({
          id: server.id,
          kind: "mcp" as const,
          name: server.name,
          description: server.description,
          on: on.has(server.id),
          error: failures[server.id] ?? running.find((one) => one.id === server.id)?.error ?? "",
        })),
      ...(skills?.skills ?? [])
        .filter((skill) => !skill.locked)
        .map((skill) => ({
          id: skill.id,
          kind: "skill" as const,
          name: skill.name,
          description: skill.summary || skill.description,
          on: skill.enabled !== false,
          error: "",
        })),
    ];
  }

  async function setServer(id: string, on: boolean): Promise<Record<string, string>> {
    const config = checked(await api?.mcp.config()).config[id];
    checked(await api?.mcp.save(id, { ...(config ?? { env: {}, arguments: {} }), enabled: on }));
    checked(await api?.mcp.setEnabled(id, on));
    if (!on) {
      await api?.mcp.stop(id);
      return {};
    }
    const started = await api?.mcp.start(id);
    return started?.state?.status === "ready" ? {} : { [id]: started?.state?.error || started?.error || "failed" };
  }

  async function models(): Promise<RemoteModelGroup[]> {
    const [installed, groups] = await Promise.all([listInstalledModels(), listAllModels()]);
    const names = installedModelDisplayNames(installed);
    const able = async (ref: string, detected: string[], unsettled: string[] = []) => {
      const forced = await missingForced(ref, detected);
      const has = (capability: "tools" | "thinking") => [detected, unsettled, forced].some((list) => (list as string[]).includes(capability));
      return { tools: has("tools"), thinking: has("thinking"), forced };
    };
    const listed = await Promise.all([
      {
        id: "local",
        label: "",
        models: await Promise.all(
          installed.map(async (model) => ({
            ref: model.name,
            name: names.get(model.name) ?? model.name,
            cloud: false,
            ...(await able(model.name, model.capabilities ?? [])),
          })),
        ),
      },
      ...groups.map(async (group) => ({
        id: group.instanceId,
        label: group.label,
        models: await Promise.all(
          group.models.map(async (model) => ({
            ref: model.ref,
            name: model.name || model.id,
            cloud: isRemote(model.ref) && model.cloud,
            ...(await able(model.ref, model.capabilities, unsettledCapabilities(model))),
          })),
        ),
      })),
    ]);
    return listed.filter((group) => group.models.length > 0);
  }

  async function modelListed(ref: string): Promise<string> {
    if (!(await models()).some((group) => group.models.some((one) => one.ref === ref))) throw new RemoteRefusal("not_found");
    return ref;
  }

  const handlers: Handlers = {
    start: async (device, _args, deviceId) => {
      closeTerminals(device, deviceId);
      watch(device, null);
      return { state: stateNow(), chats: chatsNow() };
    },
    "chats.open": async (device, args, deviceId) => {
      const { chatId } = chatNamed(args);
      device.deltas = args.deltas === true;
      watch(device, chatId);
      await readChat(chatId, deviceId);
      const { session } = chatNamed(args);
      if (session.unread) deps().store.updateSession(chatId, (one) => ({ ...one, unread: false }));
      // Another chat may have been opened during the read, and what the device holds is then that one's.
      const holder = device.chatId === chatId ? device : { ...device };
      forgetSent(holder);
      return patchFor(holder, session)!;
    },
    "chats.close": async (device) => {
      watch(device, null);
      return null;
    },
    "chats.create": async (_device, args, deviceId) => {
      const workspace = workspaceNamed(args);
      const content = text(args, "text", 400_000);
      const attachments = attachmentsOf(args);
      if (!content.trim() && !attachments.length) throw new RemoteRefusal("invalid");
      needModel(workspace);
      const chatId = generateId();
      const placedOk = placeChat(chatId, workspace, deviceId);
      deps().runs.send(chatId, content, attachments, undefined, undefined, placedOk ? deviceId : undefined);
      return { chatId };
    },
    "chats.send": async (_device, args, deviceId) => {
      const { chatId, session, workspace } = chatNamed(args);
      const content = text(args, "text", 400_000);
      const attachments = attachmentsOf(args);
      if (!content.trim() && !attachments.length) throw new RemoteRefusal("invalid");
      needModel(workspace);
      const { runs } = deps();
      const busy = runs.running.includes(chatId);
      // Without `keepDevices` the owners are tracked here, so a message behind one still being read counts as queued.
      const behind = !busy && !runs.keepDevices && reading.has(chatId);
      const placedOk = placeChat(chatId, workspace, busy || behind ? null : deviceId);
      const ownerId = placedOk ? deviceId : undefined;
      if (busy) {
        if (runs.keepDevices) {
          runs.enqueue(chatId, content, attachments, undefined, undefined, ownerId);
        } else {
          const before = new Set(liveQueues(chatId).map((item) => item.id));
          runs.enqueue(chatId, content, attachments);
          if (placedOk) {
            const added = liveQueues(chatId).find((item) => !before.has(item.id));
            ownerOf(chatId).queued.push({ id: added?.id, content, deviceId });
          }
        }
      } else {
        const waiting = behind && placedOk ? { content, deviceId } : null;
        if (waiting) ownerOf(chatId).queued.push(waiting);
        const started: unknown = runs.send(chatId, content, attachments, undefined, undefined, ownerId);
        // The run reads a chat still on disk first, and the device is told if nothing came of it.
        if (session.unloaded) await startedAfterRead(chatId, started, waiting);
      }
      return null;
    },
    "chats.unqueue": async (_device, args) => {
      const { chatId } = chatNamed(args);
      const itemId = text(args, "itemId");
      deps().runs.removeQueued(chatId, itemId);
      if (!deps().runs.keepDevices) {
        const owner = owners.get(chatId);
        if (owner) owner.queued = owner.queued.filter((item) => item.id !== itemId);
        settleChat(chatId);
      }
      return null;
    },
    "chats.stop": async (_device, args) => {
      deps().runs.stop(chatNamed(args).chatId);
      return null;
    },
    "chats.regenerate": async (_device, args, deviceId) => {
      await readChat(chatNamed(args).chatId, deviceId);
      rerun(deviceId, args, (session) => {
        const index = positionIn(session, args);
        return () => deps().runs.regenerate(session.id, index, deviceId);
      });
      return null;
    },
    "chats.continue": async (_device, args, deviceId) => {
      await readChat(chatNamed(args).chatId, deviceId);
      rerun(deviceId, args, (session) => () => deps().runs.continueGeneration(session.id, deviceId));
      return null;
    },
    "chats.version": async (_device, args, deviceId) => {
      await readChat(chatNamed(args).chatId, deviceId);
      const { chatId, session } = chatNamed(args);
      if (deps().runs.running.includes(chatId)) throw new RemoteRefusal("busy");
      const index = positionIn(session, args);
      const versions = session.messages[index].versions?.length;
      if (!versions) throw new RemoteRefusal("invalid");
      // The slot after the stored ones is the newest version.
      deps().runs.switchVersion(chatId, index, whole(args, "version", versions));
      return null;
    },
    "chats.edit": async (_device, args, deviceId) => {
      const content = text(args, "text", 400_000);
      if (!content.trim()) throw new RemoteRefusal("invalid");
      await readChat(chatNamed(args).chatId, deviceId);
      rerun(deviceId, args, (session) => {
        const index = positionIn(session, args);
        if (session.messages[index].role !== "user") throw new RemoteRefusal("invalid");
        return () => deps().runs.editMessage(session.id, index, content, deviceId);
      });
      return null;
    },
    "chats.rename": async (_device, args) => {
      const title = text(args, "title", 200).trim();
      if (!title) throw new RemoteRefusal("invalid");
      deps().store.updateSession(chatNamed(args).chatId, (one) => ({ ...one, title }));
      return null;
    },
    "chats.pin": async (_device, args) => {
      const pinned = flag(args, "pinned");
      deps().store.updateSession(chatNamed(args).chatId, (one) => ({ ...one, pinned }));
      return null;
    },
    "chats.delete": async (_device, args) => {
      const { chatId } = chatNamed(args);
      owners.delete(chatId);
      if (placed.delete(chatId)) deps().runs.setChatContext(chatId, null);
      deps().runs.forget(chatId);
      deps().store.deleteSession(chatId);
      return null;
    },
    "chats.approve": async (_device, args) => {
      const approvalId = text(args, "approvalId");
      // A lasting rule or a sandbox change alters settings, which stay on this computer.
      const answer = oneOf(args, "answer", ["once", "task", "no"] as const);
      if (!pendingStep((step) => step.approval?.id === approvalId)) throw new RemoteRefusal("not_found");
      deps().runs.answerApproval(approvalId, answer);
      return null;
    },
    "chats.answer": async (_device, args) => {
      const questionId = text(args, "questionId");
      const reply = replyOf(args);
      if (!pendingStep((step) => step.question?.id === questionId)) throw new RemoteRefusal("not_found");
      deps().runs.answerQuestion(questionId, reply);
      return null;
    },
    "composer.set": async (_device, args) => {
      const { settings, updateSettings, selectChatModel } = deps();
      const mode = oneOf(args, "mode", ["chat", "code"] as const);
      const patch: Partial<AppSettings> = {};
      if (args.effort !== undefined) {
        const effort = oneOf(args, "effort", allowedEfforts(mode, settings.allowMaxInChat));
        Object.assign(patch, pickedEffort(settings.newChatStart, effort));
        levelPicked(composerOf(mode).model, effort);
      }
      if (args.webMode !== undefined) patch.webMode = oneOf(args, "webMode", ["on", "off"] as const);
      if (args.model !== undefined) {
        const model = await modelListed(text(args, "model"));
        if (mode === "chat") selectChatModel(model);
        else patch.modelName = model;
      }
      if (Object.keys(patch).length) updateSettings(patchForMode(mode, patch));
      return null;
    },
    "projects.permission": async (_device, args) => {
      const workspace = workspaceNamed(args);
      const mode = oneOf(args, "mode", PERMISSION_MODES);
      if (!isProject(workspace) && mode === "auto") throw new RemoteRefusal("invalid");
      deps().setPermissionMode(workspace.id, mode);
      deps().runs.setProjectMode?.(workspace.id, mode);
      return null;
    },
    "models.list": models,
    "models.force": async (_device, args) => {
      const capability = oneOf(args, "capability", ["tools", "thinking"] as const);
      const on = flag(args, "on");
      await forceCapability(await modelListed(text(args, "model")), capability, on);
      return models();
    },
    "extensions.list": async () => extensions(),
    "extensions.set": async (_device, args) => {
      const kind = oneOf(args, "kind", ["mcp", "skill"] as const);
      const id = text(args, "id");
      const on = flag(args, "on");
      if (!(await extensions()).some((one) => one.kind === kind && one.id === id)) throw new RemoteRefusal("not_found");
      if (kind === "mcp") return extensions(await setServer(id, on));
      checked(await api?.skills.setEnabled(id, on));
      return extensions();
    },
    "files.list": async (_device, args) =>
      checked(await api?.files.list(projectNamed(args).id, text(args, "path", 4096))).entries ?? [],
    "files.read": async (_device, args) => {
      const file = checked(await api?.files.read(projectNamed(args).id, text(args, "path", 4096)));
      return {
        path: text(args, "path", 4096),
        text: (file.text ?? "").slice(0, LONGEST_FILE),
        dataUrl: file.isImage ? (file.dataUrl ?? "") : "",
      };
    },
    "git.status": async (_device, args) => {
      const project = projectNamed(args);
      const status = await api?.git.status(project.id);
      changesOf.set(project.id, status?.files ?? []);
      return {
        repo: Boolean(status?.available && status.isRepo),
        branch: status?.branch ?? "",
        ahead: status?.ahead ?? 0,
        behind: status?.behind ?? 0,
        files: status?.files ?? [],
      };
    },
    "git.diff": async (_device, args) => {
      const project = projectNamed(args);
      const path = text(args, "path", 4096);
      const named = (one: GitChange) => one.path === path;
      const file = changesOf.get(project.id)?.find(named) ?? (await api?.git.status(project.id))?.files?.find(named);
      if (!file) throw new RemoteRefusal("not_found");
      const untracked = file.kind === "untracked";
      const staged = file.staged && !file.unstaged;
      return (checked(await api?.git.diff(project.id, path, staged, untracked)).diff ?? "").slice(0, LONGEST_FILE);
    },
    "git.commit": async (_device, args) => {
      const project = projectNamed(args);
      const message = text(args, "message", 10_000).trim();
      const paths = textsOf(args.paths, 5000);
      if (!message || !paths.length) throw new RemoteRefusal("invalid");
      const files = (await api?.git.status(project.id))?.files ?? [];
      // A folder or a pattern would take in more than the person picked.
      if (paths.some((path) => !files.some((file) => file.path === path))) throw new RemoteRefusal("invalid");
      const others = files.filter((file) => file.staged && !paths.includes(file.path)).map((file) => file.path);
      // The commit holds what the person saw and picked, not something staged here meanwhile.
      for (const some of batches(others)) checked(await api?.git.unstage(project.id, some));
      for (const some of batches(paths)) checked(await api?.git.stage(project.id, some));
      checked(await api?.git.commit(project.id, message));
      return null;
    },
    "git.branches": async (_device, args) =>
      (checked(await api?.git.branches(projectNamed(args).id)).branches ?? []).map(({ name, current }) => ({ name, current })),
    "git.checkout": async (_device, args) => {
      checked(await api?.git.checkout(projectNamed(args).id, text(args, "branch")));
      return null;
    },
    "terminal.open": async (device, args, deviceId) => {
      const project = projectNamed(args);
      if (device.terminals.size + device.opening >= TERMINALS_PER_DEVICE) throw new RemoteRefusal("too_many");
      const size = { cols: Math.max(20, whole(args, "cols", 500)), rows: Math.max(5, whole(args, "rows", 300)) };
      device.opening += 1;
      const answer = await Promise.resolve(api?.shell.open(project.id, { ...size, defaultShell: deps().settings.defaultShell })).finally(() => {
        device.opening -= 1;
      });
      const terminalId = checked(answer).id!;
      // The device may have gone while the shell started; nobody would ever close it then.
      if (devices.get(deviceId) !== device) {
        void api?.shell.close(terminalId);
        throw new RemoteRefusal("offline");
      }
      device.terminals.add(terminalId);
      return { terminalId };
    },
    "terminal.write": async (device, args) => {
      const id = ownTerminal(device, args);
      const data = text(args, "data", 100_000);
      for (let at = 0; at < data.length; at += SHELL_WRITE) api?.shell.write(id, data.slice(at, at + SHELL_WRITE));
      return null;
    },
    "terminal.resize": async (device, args) => {
      const id = ownTerminal(device, args);
      await api?.shell.resize(id, Math.max(20, whole(args, "cols", 500)), Math.max(5, whole(args, "rows", 300)));
      return null;
    },
    "terminal.close": async (device, args) => {
      const id = ownTerminal(device, args);
      device.terminals.delete(id);
      await api?.shell.close(id);
      return null;
    },
  };

  async function handle(call: RemoteCall) {
    const { deviceId, id, name, args } = call;
    try {
      if (!Object.hasOwn(handlers, name)) throw new RemoteRefusal("unknown");
      if (!deps().workspaces.length) throw new RemoteRefusal("starting");
      if (deps().settingsUnread) throw new RemoteRefusal("settings_unread");
      let device = devices.get(deviceId);
      if (!device) {
        device = { chatId: null, sent: new Map(), sentMeta: "", sentOrder: "", deltas: false, revision: null, terminals: new Set(), opening: 0 };
        devices.set(deviceId, device);
      }
      const fields = typeof args === "object" && args !== null ? (args as Arguments) : {};
      const value = await handlers[name as RemoteCallName](device, fields, deviceId);
      await api?.remote.reply({ deviceId, id, value });
    } catch (error) {
      const refused = error instanceof RemoteRefusal;
      if (!refused) swallowed("remote", `a device's ${name} failed`)(error);
      await api?.remote
        .reply({ deviceId, id, error: refused ? error.message : "failed" })
        .catch(swallowed("remote", "a device left before its answer"));
    }
  }

  function flush() {
    timer = null;
    wait = PUSH_WAIT_MS;
    if (!devices.size || !deps().workspaces.length) return;

    const state = stateNow();
    const stateText = JSON.stringify(state);
    if (stateText !== sentState) push("", "state", state);
    sentState = stateText;

    const chats = chatsNow();
    const chatsText = JSON.stringify(chats);
    if (chatsText !== sentChats) push("", "chats", chats);
    sentChats = chatsText;

    for (const [deviceId, device] of devices) {
      const session = device.chatId ? deps().store.getSession(device.chatId) : undefined;
      // One still being read would show as empty.
      const patch = session && !session.unloaded && patchFor(device, session);
      if (!patch) continue;
      push(deviceId, "chat", patch);
      if (JSON.stringify([patch.messages, patch.deltas]).length > HEAVY_PATCH) wait = HEAVY_WAIT_MS;
    }
  }

  return {
    handle,
    /** Tells the devices what changed, gathering a burst of changes into one message. */
    sync() {
      if (devices.size && !timer) timer = setTimeout(flush, wait);
    },
    /** Keeps online devices connected and stops only the running turns and queued items of any removed device. */
    keep(connected: string[], paired: string[] = connected) {
      pairedNow = paired;
      const { keepDevices } = deps().runs;
      if (keepDevices) {
        keepDevices(paired);
      } else {
        for (const [chatId, owner] of [...owners]) {
          const removed = owner.queued.filter((item) => !paired.includes(item.deviceId));
          owner.queued = owner.queued.filter((item) => paired.includes(item.deviceId));
          const claimed = new Set<string>();
          for (const item of removed) {
            const id = item.id ?? liveQueues(chatId).find((queued) => !claimed.has(queued.id) && queued.content === item.content)?.id;
            if (id) {
              claimed.add(id);
              deps().runs.removeQueued(chatId, id);
            }
          }
          if (owner.runningBy && !paired.includes(owner.runningBy)) {
            owner.runningBy = null;
            deps().runs.stop(chatId);
          }
          settleChat(chatId);
        }
      }
      for (const [deviceId, device] of devices) {
        if (connected.includes(deviceId)) continue;
        closeTerminals(device);
        watch(device, null);
        devices.delete(deviceId);
      }
    },
    /** Closes every open shell and cancels pending pushes without stopping running chats on unmount. */
    closeAll() {
      if (timer) clearTimeout(timer);
      timer = null;
      for (const device of devices.values()) {
        closeTerminals(device);
        watch(device, null);
      }
      devices.clear();
    },
    terminalData(terminalId: string, data: string) {
      for (const [deviceId, device] of devices)
        if (device.terminals.has(terminalId)) push(deviceId, "terminal", { terminalId, data });
    },
    terminalExit(terminalId: string, exitCode: number) {
      for (const [deviceId, device] of devices)
        if (device.terminals.delete(terminalId)) push(deviceId, "terminal", { terminalId, exitCode });
    },
  };
}

export type RemoteHost = ReturnType<typeof createRemoteHost>;
