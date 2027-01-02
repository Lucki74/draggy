import type { AgentTurn } from "../chat/agentPolicy";
import type { CompactOutcome } from "./taskManager";
import type { OutOfContextInfo } from "./agentLoop";
import type { Attachment, BudgetSettings, ChatSession, CompactionState, Message, PermissionMode, QueuedMessage } from "../types";

/** `HostView` of `core/crates/agent/src/task_manager/line.rs`: what the window's `TaskHost` getters return. */
export interface CoreHostView {
  model: string | null;
  planModel: string | null;
  workspaceId: string;
  permissionMode: PermissionMode;
  projectModes?: Record<string, PermissionMode>;
  cloudModels: string[];
  oneTurnAtATime: boolean;
  fixedContext: boolean;
  /** The window's words for the keys Rust writes into a chat. */
  strings: Record<string, string>;
  /** The spending limits Rust checks each turn against. */
  budgets: BudgetSettings | null;
}

/** The part of a chat's context Rust keeps; the callbacks and the environment stay in the window. */
export interface CoreChatContext {
  workspaceId?: string;
  model?: string | null;
  permissionMode?: PermissionMode;
  followsProjectMode?: boolean;
  unattended: boolean;
  /** The context goes when the chat's turn ends, before its next turn is chosen. */
  endsWithTurn: boolean;
}

type Chat = { chatId: string };
type Send = Chat & { content: string; attachments?: Attachment[]; typedText?: string; agent?: AgentTurn; title: string };

/** `TaskCommand` of `src-tauri/src/agent/chats/protocol.rs`: one call of the task manager, as `agent:task` takes it. */
export type CoreTaskCommand =
  | { type: "attach" }
  | { type: "resend"; runId: string }
  | { type: "configure"; view: CoreHostView }
  | ({ type: "chatContext"; context: CoreChatContext | null } & Chat)
  | ({ type: "send" } & Send)
  | ({ type: "sendNow" } & Send)
  | ({ type: "enqueue" } & Send)
  | ({ type: "steer"; content: string; title: string } & Chat)
  | ({ type: "unsteer"; note: string } & Chat)
  | ({ type: "editQueued"; id: string; content: string; typedText?: string; agent?: AgentTurn } & Chat)
  | ({ type: "removeQueued"; id: string } & Chat)
  | ({ type: "restoreQueued"; items: QueuedMessage[] } & Chat)
  | ({ type: "moveQueued"; id: string; offset: number } & Chat)
  | ({ type: "sendQueuedNow"; id: string } & Chat)
  | ({ type: "stop" } & Chat)
  | ({ type: "forget" } & Chat)
  | { type: "stopAll" }
  | ({ type: "regenerate"; index?: number } & Chat)
  | ({ type: "editMessage"; index: number; content: string } & Chat)
  | ({ type: "switchVersion"; index: number; version: number } & Chat)
  | ({ type: "rewindTo"; index: number } & Chat)
  | ({ type: "continue" } & Chat)
  | ({ type: "dismissOutOfContext" } & Chat)
  | ({ type: "resumeResearch"; runId: string; content: string; title: string } & Chat)
  | ({ type: "compact" } & Chat)
  | { type: "create"; session: ChatSession }
  | ({ type: "append"; message: Message; title: string } & Chat)
  | ({ type: "foldStarted"; tokens: number } & Chat)
  | ({ type: "dismissNotice"; messageId: string } & Chat);

/** What `compact` answers at once: nothing to fold, not while the chat runs, or folding until `folded` says how. */
export type CoreFoldStart = "nothing" | "busy" | "folding";

/** What runs and waits, as `attach` answers it. */
export interface CoreTaskSnapshot {
  running: string[];
  queues: Record<string, QueuedMessage[]>;
  steers: Record<string, string[]>;
}

/** What a turn asks the window for before it starts: its setup, built from the window's model probe and settings. */
export interface CoreSetupRequest {
  chatId: string;
  model: string;
  isRetry: boolean;
  isContinuation: boolean;
  resumeResearchRunId?: string;
  /** Rust holds a context of the chat's own (a compare column or a routine). */
  hasContext: boolean;
  growFrom?: OutOfContextInfo;
  measuredKey: string;
}

/** A fold the window writes the summary for. */
export interface CoreFoldDone {
  compaction: CompactionState;
  tokens: number;
}

/** `TasksEvent` of `protocol.rs`, on `agent:tasks`. */
export type CoreTasksEvent =
  | { type: "running"; chats: string[] }
  | { type: "ended"; chatId: string; aborted: boolean; failed: boolean; continuing: boolean; idle: boolean }
  | { type: "saveFailed"; chatId: string; reason: string }
  | { type: "folded"; chatId: string; outcome: CompactOutcome }
  | ({ type: "setupRequest"; requestId: string } & CoreSetupRequest)
  | { type: "windowRequest"; requestId: string; model: string; cut: OutOfContextInfo }
  | { type: "foldRequest"; requestId: string; chatId: string; manual: boolean }
  | { type: "cancel"; requestId: string };
