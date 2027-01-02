import type {
  Attachment,
  DirectoryEntry,
  EffortLevel,
  GitChange,
  Message,
  PermissionMode,
  UserReply,
} from "../types";
import type { AppMode } from "../app/modes";
import type { SmartState } from "../app/riskModel";
import type { ForcedCapability } from "../llama";
import type { Delta } from "./delta";

/** What a paired phone or laptop may ask of the app, and what it gets back. Anything not named here is refused,
 * so settings, API keys and lasting approvals have no way in. */

export type ChatStatus = "waiting" | "running" | "failed" | "done";

export interface RemoteChatSummary {
  id: string;
  title: string;
  workspaceId: string;
  updatedAt: number;
  status: ChatStatus;
  unread: boolean;
  pinned: boolean;
}

export interface RemoteProject {
  id: string;
  name: string;
  permissionMode: PermissionMode;
}

export interface RemoteComposer {
  model: string;
  effort: EffortLevel;
  webMode: "on" | "off";
}

export interface RemoteState {
  language: string;
  showMetrics: boolean;
  allowMaxInChat: boolean;
  defaultWorkspaceId: string;
  chatPermissionMode: PermissionMode;
  /** A Mac without its sandbox VM, where commands run on the computer itself. The permission texts say so. */
  commandsOutside: boolean;
  /** What the Smart mode can do on the computer, for its line in the permission menu. */
  smart: SmartState;
  projects: RemoteProject[];
  composer: Record<AppMode, RemoteComposer>;
}

export interface RemoteChatMeta {
  id: string;
  title: string;
  workspaceId: string;
  updatedAt: number;
  running: boolean;
  outOfContext: boolean;
  queue: { id: string; content: string }[];
}

/** An open chat: its whole order, with only the messages the device does not hold yet. */
export interface RemoteChatPatch {
  chat: RemoteChatMeta;
  /** Left out when it is the order the device already has. */
  order?: string[];
  messages: Message[];
  /** Changes to messages the device holds, by message id. */
  deltas?: [string, Delta][];
  /** Numbers what a device that takes deltas is sent. */
  revision?: number;
  /** The revision this one builds on. Without it, the patch is the whole chat. */
  base?: number;
}

export interface RemoteModel {
  ref: string;
  name: string;
  cloud: boolean;
  tools: boolean;
  thinking: boolean;
  /** Which of the two were turned on by hand, against what was detected. */
  forced: ForcedCapability[];
}

export interface RemoteModelGroup {
  id: string;
  label: string;
  models: RemoteModel[];
}

export interface RemoteExtension {
  id: string;
  kind: "mcp" | "skill";
  name: string;
  description: string;
  on: boolean;
  error: string;
}

export interface RemoteFile {
  path: string;
  text: string;
  dataUrl: string;
}

export interface RemoteGitStatus {
  repo: boolean;
  branch: string;
  ahead: number;
  behind: number;
  files: GitChange[];
}

/** Each request with its arguments and its answer. */
export interface RemoteApi {
  start: { args: Record<string, never>; result: { state: RemoteState; chats: RemoteChatSummary[] } };
  /** `deltas` says the device can take them. An interface from before they existed gets whole messages. */
  "chats.open": { args: { chatId: string; deltas?: boolean }; result: RemoteChatPatch };
  "chats.close": { args: Record<string, never>; result: null };
  "chats.create": { args: { workspaceId: string; text: string; attachments: Attachment[] }; result: { chatId: string } };
  "chats.send": { args: { chatId: string; text: string; attachments: Attachment[] }; result: null };
  "chats.unqueue": { args: { chatId: string; itemId: string }; result: null };
  "chats.stop": { args: { chatId: string }; result: null };
  "chats.regenerate": { args: { chatId: string; messageId: string }; result: null };
  "chats.continue": { args: { chatId: string }; result: null };
  "chats.version": { args: { chatId: string; messageId: string; version: number }; result: null };
  "chats.edit": { args: { chatId: string; messageId: string; text: string }; result: null };
  "chats.rename": { args: { chatId: string; title: string }; result: null };
  "chats.pin": { args: { chatId: string; pinned: boolean }; result: null };
  "chats.delete": { args: { chatId: string }; result: null };
  "chats.approve": { args: { approvalId: string; answer: "once" | "task" | "no" }; result: null };
  "chats.answer": { args: { questionId: string; reply: UserReply | null }; result: null };
  "composer.set": { args: { mode: AppMode; model?: string; effort?: EffortLevel; webMode?: "on" | "off" }; result: null };
  "projects.permission": { args: { workspaceId: string; mode: PermissionMode }; result: null };
  "models.list": { args: Record<string, never>; result: RemoteModelGroup[] };
  /** Turns tools or thinking on for a model detected without them, or back off. */
  "models.force": { args: { model: string; capability: ForcedCapability; on: boolean }; result: RemoteModelGroup[] };
  "extensions.list": { args: Record<string, never>; result: RemoteExtension[] };
  "extensions.set": { args: { kind: "mcp" | "skill"; id: string; on: boolean }; result: RemoteExtension[] };
  "files.list": { args: { workspaceId: string; path: string }; result: DirectoryEntry[] };
  "files.read": { args: { workspaceId: string; path: string }; result: RemoteFile };
  "git.status": { args: { workspaceId: string }; result: RemoteGitStatus };
  "git.diff": { args: { workspaceId: string; path: string }; result: string };
  "git.commit": { args: { workspaceId: string; paths: string[]; message: string }; result: null };
  "git.branches": { args: { workspaceId: string }; result: { name: string; current: boolean }[] };
  "git.checkout": { args: { workspaceId: string; branch: string }; result: null };
  "terminal.open": { args: { workspaceId: string; cols: number; rows: number }; result: { terminalId: string } };
  "terminal.write": { args: { terminalId: string; data: string }; result: null };
  "terminal.resize": { args: { terminalId: string; cols: number; rows: number }; result: null };
  "terminal.close": { args: { terminalId: string }; result: null };
}

export type RemoteCallName = keyof RemoteApi;

/** What the app sends on its own. */
export interface RemoteEvents {
  state: RemoteState;
  chats: RemoteChatSummary[];
  chat: RemoteChatPatch;
  terminal: { terminalId: string; data: string } | { terminalId: string; exitCode: number };
  resync: null;
}
