import type { CloudImageList } from "./images/cloudImageOptions";
import type { ProviderState } from "./ai/providers";
import type { PriceTable } from "./stats/cost";
import type { AgentTurn } from "./chat/agentPolicy";
import type { CommandPaths } from "./agent/commandPaths";

/** Drops one listener from a main-process channel, leaving the others alone. */
export type Unsubscribe = () => void;

export interface DriveBenchmark {
  seqMBps: number;
  expertMBps: number;
  rand4kMBps: number;
  rand4kIops: number;
  unbuffered: boolean;
  at: number;
  volume: string;
  sizeGB: number;
}

export interface HardwareDrive {
  volume: string;
  diskId: string | null;
  diskKey: string;
  name: string;
  bus: "nvme" | "sata" | "usb" | "unknown";
  role: "good" | "slow" | "refuse" | "unknown";
  sizeBytes: number;
  freeBytes: number;
  benchmark: DriveBenchmark | null;
}

export interface TierPlan {
  engine: "colibri" | "llamacpp" | "none";
  refusal?: { reason: string; suggestion: string };
  vram: { denseGB: number; expertGB: number; kvGB: number };
  ram: { denseGB: number; expertCacheGB: number; kvGB: number; reserveGB: number };
  disk: { volume: string | null; mirrors: string[]; coldGB: number };
  warnings: string[];
  estimated: boolean;
  expectedHitRate?: [number, number];
  expectedTokPerSec?: [number, number] | null;
  bottleneck?: "disk" | "vram" | "ram-bandwidth";
  needsDiskTest?: boolean;
  /** The speed range comes from replies measured on this computer, not from the estimate. */
  measured?: boolean;
}

export interface CatalogModel {
  id: string;
  name: string;
  repo: string;
  totalGB: number;
  denseGB: number;
  routedGB: number;
  ramMinGB: number;
  ramGoodGB: number;
  estimated?: boolean;
  downloaded: { dir: string; complete: boolean } | null;
  plan: TierPlan;
}

export interface HardwareReport {
  ram: { totalGB: number; availableGB: number };
  gpu: { name: string | null; vramGB: number; unified: boolean };
  cpu: { model: string | null; logical: number; physical: number; performance: number };
  drives: HardwareDrive[];
  smartAppControl: "off" | "on" | "evaluation" | "unknown";
}


export interface SystemSpecs {
  cpu: string;
  ram: number;
  vram: number;
  unifiedMemory?: boolean;
  /** The graphics card's name, when the OS GPU report gives one. */
  gpu?: string | null;
  platform?: string;
  arch?: string;
}

/** `content` of a `video/*` or `audio/*` attachment is `draggy-video:` followed by a `VideoRef` or `SoundRef` as JSON;
 * the bytes stay in storage. */
export interface Attachment {
  name: string;
  type: string;
  content: string;
}

/** What ffprobe reported for a stored video. */
export interface VideoMeta {
  duration_s: number;
  fps: number;
  width: number;
  height: number;
  codec: string;
  rotation: number;
  has_audio: boolean;
  frame_count_estimate: number;
}

export interface VideoRef {
  kind: "video";
  hash: string;
  name: string;
  meta: VideoMeta | null;
}

export interface SoundRef {
  kind: "sound";
  hash: string;
  name: string;
  /** Null where the file does not say. */
  duration_s: number | null;
  /** What speech recognition heard. Absent while nobody wrote it down, empty when there were no words. */
  words?: string;
}

export type VideoSegmentKind = "static" | "motion";

export interface VideoSegment {
  start_s: number;
  end_s: number;
  rep_s: number;
  change_score: number;
  kind: VideoSegmentKind;
  changes: number;
}

export interface VideoIndex {
  version: number;
  meta: VideoMeta;
  sample_fps: number;
  segments: VideoSegment[];
}

export type VideoIndexState =
  | { hash: string; status: "pending" }
  | { hash: string; status: "running"; progress: number }
  | { hash: string; status: "ready"; progress: number }
  | { hash: string; status: "failed"; code: string; error: string };

/** A refusal from the video channels; `code` is one of the `E_*` names. */
export interface VideoRefusal {
  success: false;
  code?: string;
  error: string;
  cancelled?: boolean;
}

export interface VideoImage {
  mime: string;
  data: string;
}

export type VideoReply<T> = ({ success: true } & T) | VideoRefusal;

export interface LibraryModel {
  name: string;
  /** Hugging Face repo to download from, when `name` is only a display title. */
  repo?: string;
  description: string;
  capabilities: string[];
  sizes: string[];
}

export interface SearchResult {
  title: string;
  url: string;
  snippet: string;
  /** Short tag of the provider for papers, wiki and code results. */
  source?: string;
  year?: number;
  authors?: string;
  doi?: string;
}

/** Why a browser step failed: a stable code to branch on, a sentence, and what the model can try next. */
export interface BrowserFailure {
  code: string;
  message: string;
  hint: string;
}

/** The agent asking to act on a site or to do something that cannot be undone. */
export interface BrowserConsentAsk {
  id: string;
  /** The chat whose model asks. */
  chatId?: string;
  host: string;
  reason: BrowserConsentReason;
}

/** What the step looks like it does. `name` is the start of what the page calls the button. */
export type BrowserConsentReason = { kind: "risky"; name: string } | { kind: "form" | "enter" | "frame" | "unnamed" | "space" };

/** Who runs an acting step: the chat a question about it names, and an id that a stop of the turn can name. */
export interface BrowserCaller {
  chatId?: string;
  stepId: string;
}

/** A new question, or the id of one that was answered, ran out of time or was cut off. */
export type BrowserConsentEvent = BrowserConsentAsk | { id: string; settled: true };

export type BrowserResult<T = object> = ({ ok: true } & T) | { ok: false; error: BrowserFailure };

export interface BrowserElement {
  index: number;
  type: "button" | "link" | "input" | "select";
  text: string;
  href?: string;
  value?: string;
  x: number;
  y: number;
}

export interface DownloadProgressEvent {
  percent: number;
  completed: number;
  total: number;
}

/** One line the renderer logger batches to the main process. Mirrors the main process logger's shape. */
export interface LogEntry {
  level: "DEBUG" | "INFO" | "WARN" | "ERROR";
  context: string;
  message: string;
  correlationId?: string | null;
  data?: unknown;
  error?: { name?: string; message?: string; stack?: string };
}

export interface DiagnosticsChoices {
  includeDebug?: boolean;
  includeDumps?: boolean;
}

export interface LogLevelState {
  level: string;
  scopes: string[];
  keep: boolean;
  until: number | null;
}

export interface LibraryHit {
  id: number;
  name: string;
  path: string;
  heading: string;
  text: string;
  score: number;
  /** The first line of the passage in its file, or 0 when it could not be placed. */
  line?: number;
}

export type KnowledgeEmbedder =
  | { kind: "local" }
  | { kind: "cloud"; url: string; model: string };

export type KnowledgeStore =
  | { kind: "embedded" }
  | { kind: "qdrant"; url: string; collection: string }
  | { kind: "chroma"; url: string; collection: string };

export interface KnowledgeStack {
  embedder: KnowledgeEmbedder;
  store: KnowledgeStore;
}

export interface LibraryPassage {
  path: string;
  name: string;
  heading: string;
  line: number;
  end: number;
  lines: { n: number; text: string }[];
}

export interface LibrarySource {
  id: number;
  path: string;
  /** Which workspace indexed it, and the only one that searches it. */
  workspaceId?: string;
  addedAt: number;
  files: number;
  chunks: number;
}

export interface LibraryStats {
  sources: number;
  files: number;
  chunks: number;
  embedModel: string;
  ceiling: number;
}

export interface LibraryProgress {
  phase: "indexing" | "done";
  current: number;
  total: number;
  file: string;
}

export interface IndexResult {
  success: boolean;
  error?: string;
  indexed?: number;
  skipped?: number;
  failed?: number;
  chunks?: number;
  files?: number;
}

export interface CommandResult {
  success: boolean;
  error?: string;
  exitCode?: number | null;
  signal?: string | null;
  timedOut?: boolean;
  cancelled?: boolean;
  /** What it printed, errors included, in order. The middle of a long output is cut. */
  output?: string;
  truncated?: boolean;
  durationMs?: number;
  shell?: string;
  /** What appeared in its folder meanwhile, of the kinds a person looks at. */
  files?: CommandFiles;
  /** Why the command ran in another shell than the one asked for. */
  notice?: string;
  /** The sandbox: what the guest did to git in the project so far. */
  gitNotice?: SandboxGitNotice;
  /** Why the sandbox did not run the command, so the step says it in the user's language. */
  sandbox?: SandboxStatus;
  /** Set when the command was moved to the background and is still running as this task. */
  detached?: boolean;
  /** With `detached`: the command itself ended, and what runs on is a program it started. With `timedOut`: the command
   * may run on, since nothing here can end one that has administrator rights on Windows. */
  left?: boolean;
  background?: boolean;
  taskId?: string;
  task?: BackgroundTask;
  /** The folder the command ended in, when that is outside the project and was not followed. */
  outside?: string;
  notice?: string;
}

/** A file a person would look at that appeared in the command's folder while the command ran. */
export interface CommandFile {
  path: string;
  /** The folder `files.read` and Open look in: a project, or `chat:` and the chat's ID for its own folder. */
  workspaceId: string;
}

export interface CommandFiles {
  files: CommandFile[];
  /** There were more than the list holds. */
  more?: boolean;
}

export type BackgroundTaskStatus = "running" | "exited" | "failed" | "stopped";

export interface BackgroundTask {
  /** `chatId/tN`, unique across chats. */
  uid: string;
  /** `tN`, the id the model uses within its chat. */
  id: string;
  chatId: string;
  command: string;
  shell: string;
  mode: "pty" | "pipe" | "adopted";
  status: BackgroundTaskStatus;
  exitCode: number | null;
  signal: string | null;
  startedAt: number;
  endedAt: number | null;
  /** True while the task runs on a terminal the user or the model can type into. */
  canInput: boolean;
  lastLine: string;
  error: string | null;
}

export interface TaskInboxItem {
  uid: string;
  id: string;
  command: string;
  status: BackgroundTaskStatus;
  exitCode: number | null;
  durationMs: number;
  tail: string;
}

export type TaskEvent =
  | { type: "started"; chatId: string; task: BackgroundTask }
  /** `total` counts the task's output up to the end of this chunk, in characters. */
  | { type: "output"; chatId: string; uid: string; chunk: string; total: number }
  | { type: "ended"; chatId: string; task: BackgroundTask; wake: boolean };

export interface RunnerProbe {
  success: boolean;
  python: boolean;
  pythonCommand: string | null;
  javascript: boolean;
  platform: string;
}

export interface UpdaterState {
  status: "idle" | "disabled" | "checking" | "available" | "current" | "downloading" | "installing" | "error";
  version: string | null;
  percent: number;
  notes: string | null;
  /** When the update was published, in milliseconds. */
  releasedAt?: number | null;
  /** Bytes to download, when the feed says. */
  size?: number | null;
  /** With status "error": what failed. */
  failed?: "check" | "download" | "install" | null;
  /** Why, as a code: timeout, unreachable, server, feed or other. */
  reason?: string | null;
  /** A newer local engine build that was found and not installed: auto-update is off or a model is running. */
  engine?: string | null;
  /** The last try to install `engine` failed; Diagnostics has why. */
  engineFailed?: boolean;
  /** True while the user-triggered engine update is downloading or swapping in. */
  engineInstalling?: boolean;
  /** True when the user asked to install `engine` while a local model server was still running. */
  engineBusy?: boolean;
  /** The build the last engine check installed. */
  engineInstalled?: string | null;
  /** When a check last got an answer, in milliseconds. */
  checkedAt?: number | null;
}

export interface BrowserBarState {
  url: string;
  title: string;
  canGoBack: boolean;
  canGoForward: boolean;
  loading: boolean;
  adblock: boolean;
}

/** One of the user's own pane tabs. The agent's tabs are never listed. */
export interface BrowserTabItem {
  index: number;
  title: string;
  url: string;
  active: boolean;
}

export type BrowserTabAction = "list" | "new" | "select" | "close" | "select-agent";

export type BrowserAgentMode = "idle" | "active" | "paused" | "takeover" | "needs_user" | "closed";

export type BrowserHandoffKind = "captcha" | "login" | "sensitive_field";

/** What the agent is doing in the browser. Fields past `step` are optional so older senders still fit. */
export interface BrowserAgentState {
  active: boolean;
  step: string | null;
  mode?: BrowserAgentMode;
  targetRef?: string | null;
  /** The element's name, at most 48 characters; never text the agent typed. */
  targetLabel?: string | null;
  stepCount?: number;
  url?: string;
  title?: string;
  /** Only the host of the page that needs the user. */
  handoff?: { kind: BrowserHandoffKind; host: string } | null;
  isolated?: boolean;
  visionCaptioner?: boolean;
  /** A JPEG of the agent's page on macOS and Linux, where its Chrome has no window. */
  previewDataUrl?: string | null;
}

/** The user's input on the agent's page while they are in control. Points are fractions of the picture. */
export type BrowserAgentInput =
  | { kind: "click"; x: number; y: number }
  | { kind: "type"; text: string }
  | { kind: "key"; key: string }
  | { kind: "scroll"; dx: number; dy: number }
  | { kind: "history"; action: "back" | "forward" | "reload" };

export interface AppInfo {
  version: string;
  node: string;
  chrome: string;
  platform: string;
  arch: string;
  packaged: boolean;
  /** Whether the system has a way to ask for administrator rights. */
  canElevate: boolean;
}

/** Why the key to the saved keys could not be had. `missing` is a keyring that answers and has no such key. */
export type KeyringProblem = "locked" | "unreachable" | "missing" | "file";

export interface KeyringStatus {
  /** The user's choice: the system's keyring, or a file. */
  wanted: boolean;
  /** Where the key is now. */
  inKeyring: boolean;
  /** Set while the saved keys cannot be used. */
  locked: KeyringProblem | null;
  /** Set when the last move to the chosen place did not happen. */
  notMoved: KeyringProblem | null;
}

export interface StorageStats {
  chats: number;
  messages: number;
  attachments: number;
  attachmentBytes: number;
}

/** A chat's fields and the messages that changed since it was last saved. */
export interface ChangedMessagesSave {
  chat: object;
  changed: { position: number; message: Message }[];
  /** How many messages the chat has now. */
  count: number;
  /** The reply still being written, which search leaves out until it is finished. */
  live: string | null;
}

export interface ChatSearchHit {
  chatId: string;
  messageId: string;
  title: string;
  excerpt: string;
}

/** A file the model wrote, as it exists on disk right now. */
export interface DirectoryEntry {
  name: string;
  path: string;
  isDirectory: boolean;
  size: number;
  modified: number;
}

export interface FileWriteResult {
  success: boolean;
  path?: string;
  /** What to pass to a revert, if the user wants the change undone. */
  checkpointId?: number;
  created?: boolean;
  error?: string;
}

export interface FileSearchHit {
  path: string;
  name: string;
  /** Set when the search was for text rather than a file name. */
  line?: number;
  text?: string;
}

/** One change Draggy made to a file, and what it looked like beforehand. */
export interface Checkpoint {
  id: number;
  workspaceId: string;
  chatId: string | null;
  path: string;
  action: "write" | "delete" | "move";
  detail: string | null;
  beforeHash: string | null;
  afterHash: string | null;
  createdAt: number;
}

export interface CheckpointState {
  id: number;
  path: string;
  action: Checkpoint["action"];
  /** For a move, where the file came from. */
  from: string | null;
  beforeHash: string | null;
  /** For a move, the moved file's hash: null for a folder, or a move recorded before moves kept one. */
  afterHash: string | null;
  /** What the path holds now: a file's hash, "folder", or null for nothing. */
  disk: string | null;
  /** For a move, what its source path holds now. */
  fromDisk: string | null;
  /** Why undoing this change would fail before it starts. */
  blocked: string | null;
}

export interface CreatedFile {
  name: string;
  path: string;
  size: number;
  /** Milliseconds since the epoch. */
  modified: number;
  extension: string;
}

export interface SearchStepLibraryHit {
  name: string;
  path: string;
  score: number;
  /** The chunk id, used to show the cited passage. */
  id?: number;
  line?: number;
}

/** Why an archive was not imported: a newer format, over the size or file caps, or not a sound session file. */
export type SessionImportRefusal = "newer" | "too-large" | "invalid";

export interface SubagentStepState {
  task: string;
  label: string;
  status: "queued" | "running" | "done" | "stopped" | "failed";
  readOnly: boolean;
  toolCount: number;
  steps: SearchStep[];
  summary?: string;
  /** The child's whole answer, kept only when the summary the parent got had to cut it. */
  reply?: string;
}

/** A write or an edit as the model asked for it, before it is made. */
export interface AskedChange {
  /** Where the file is: a subagent may work in a copy of the project of its own. */
  workspaceId: string;
  /** For an edit: the text it replaces. A write has none and replaces the whole file. */
  find?: string;
  text: string;
  /** For an edit: in how many places `find` must stand. */
  times?: number;
}

export interface SearchStep {
  id: string;
  type:
    | "thinking"
    /** The GGUF engine loading the weights, gone again at the first token. */
    | "loading"
    /** Prose written between two tool calls. In the step list so it stays where it was written,
     * rather than collected up after the tool activity. */
    | "text"
    | "searching"
    | "results"
    | "opening"
    | "reading"
    | "error"
    | "navigating"
    | "clicking"
    | "typing"
    | "loaded"
    | "scanned"
    | "create_file"
    /** A change to a file of the user's, which can be undone. */
    | "edit_file"
    /** A note saved to the user's or the project's memory. */
    | "memory"
    | "library"
    | "run_code"
    /** A tool call waiting on the user, with the buttons to answer it. */
    | "approval"
    /** A question the model put to the user, with the form to answer it. */
    | "question"
    /** A research plan waiting on the user to edit and approve it. */
    | "research_plan"
    /** The live record of an approved research run: sources, notes and budget. */
    | "research_run"
    /** The model writing down what it is going to do. */
    | "plan"
    /** A skill's instructions loaded, by the model or by a slash command. */
    | "skill"
    /** An extension answering with a small interface of its own. */
    | "app"
    /** A look at the project's git repository. */
    | "git"
    /** A command run in the project's folder, with what it printed. */
    | "command"
    /** A tool borrowed from an MCP server, so the timeline shows those too. */
    | "extension"
    /** A picture made by the local image engine, shown as a card. */
    | "image"
    /** A child agent run started by run_subagent, shown as a card. */
    | "subagent"
    /** A look at an attached video: its timeline, a range of frames or one frame. Text only in history. */
    | "video"
    /** A note the user added while the turn ran, handed to the model at its next step. */
    | "steer"
    /** A tool call still being written by the model. Display only: replaced by the real step once it runs. */
    | "tool_call";
  content: string;
  /** The tool whose call pushed the step. A live "tool_call" row gets it once the name arrives. */
  tool?: string;
  /** On a "tool_call" step: the arguments so far. Never saved, never sent to the model. */
  liveArgs?: {
    entries: { key: string; value: string; kind: "string" | "json"; open: boolean }[];
    invalid: boolean;
    complete: boolean;
  };
  thoughtTime?: number;
  /** On a "thinking" step with no content: the reasoning tokens a provider counted without sending their text. */
  hiddenTokens?: number;
  isComplete?: boolean;
  /** The user stopped the turn while this call ran or waited, so what it did is not known to be done. */
  unfinished?: boolean;
  /** For a step that opened or read a web page, the address. The group title names the site. */
  url?: string;
  /** For a skill step whose instructions loaded, the skill's id, which keeps it loaded afterwards. */
  skill?: string;
  /** For a tool_search step, the external tools it loaded, which stay declared afterwards. */
  loadedTools?: string[];
  results?: SearchResult[];
  /** Lines the file had, for the result line under a finished read. */
  lines?: number;
  /** Why a failed step failed, shown under it. */
  reason?: string;
  /** A command that ran but exited non-zero or timed out: it keeps its output and shows as failed. */
  failed?: boolean;
  filepath?: string;
  filename?: string;
  fileContent?: string;
  /** On a "create_file" step: the context ran out mid-file, so nothing was saved. */
  cut?: boolean;
  libraryHits?: SearchStepLibraryHit[];
  language?: string;
  stdout?: string;
  stderr?: string;
  /** On a "command" step: the id the main process knows the run by, which lets it be sent to the background. */
  runId?: string;
  /** On a "command" step that runs as administrator: why, in the model's words, which nobody has checked. */
  adminReason?: string;
  /** On a "command" step: the files that appeared while it ran. */
  commandFiles?: CommandFiles;
  /** On a "command" step: the background task it became or started as. */
  taskId?: string;
  /** On an "edit_file" step: what to hand a revert, and what changed. */
  checkpointId?: number;
  before?: string;
  after?: string;
  /** On an "edit_file" step: the file was new, moved or deleted rather than changed. */
  change?: "created" | "moved" | "deleted";
  /** On an "app" step: the widget an extension returned, and who sent it. */
  app?: { serverId: string; html: string };
  /** On an "approval" step: the call the user is being asked about. */
  approval?: {
    id: string;
    tool: string;
    target?: string | null;
    reason: string;
    /** "command" for a shell command, shown as the command itself. */
    kind?: "command";
    /** For a command: what "always allow" would remember. Empty, for any tool, when no answer can be remembered. */
    allows?: string[];
    /** Why a command would run on this computer: no sandbox is ready, so the card offers no Always. */
    sandbox?: "notSetUp" | "failed" | "unavailable" | "mac";
    /** The model asked for run_command, which runs in the sandbox if it is ready by the answer. Without it the
     * command runs on this computer whatever the sandbox does meanwhile. */
    rerouted?: boolean;
    /** The turn left YOLO, whose commands run on this computer. */
    outside?: boolean;
    /** Smart mode: what the risk check found in the command, shown on the card. */
    concern?: import("./agent/smart").Concern;
    /** What the call would write to the file `target` names, for the card. Gone once it is answered. */
    change?: AskedChange;
    /** What else the call was given, one argument a line, for the card. Gone once it is answered. */
    given?: string;
  };
  /** What the user answered. Absent while the card is still waiting. */
  answer?: ApprovalAnswer;
  /** On a "question" step: what the model asked. */
  question?: UserQuestion;
  /** On a "question" step: the reply, or "cancelled". Absent while the form is still waiting. */
  reply?: UserReply | "cancelled";
  /** On a "research_plan" step: the plan the model drafted. */
  researchPlan?: import("./research/run").ResearchPlan;
  /** On a "research_plan" step: the deepest research the settings allowed when the plan was drafted. */
  researchMaxDepth?: import("./research/run").Depth;
  /** On a "research_run" step: where the run stands. */
  researchRun?: import("./research/runView").ResearchRunView;
  /** On a read_url step: the address, so a failed read can be retried or opened in the browser. */
  retryUrl?: string;
  /** On a read_url step: the page as the reply's marks name it, and the passages they stand on. */
  cited?: import("./research/webMarks").CitedPage;
  /** On a "loading" step: the model being loaded, and when it started, to count the seconds. */
  model?: string;
  startedAt?: number;
  /** On a "loading" step: the model is up, and the request waits for the engine to take it. */
  loaded?: boolean;
  /** On a "loading" step: how far the engine is with reading the prompt. */
  prompt?: import("./ai/llamaStream").PromptProgress;
  /** How long the step ran, for the verbose view. */
  tookMs?: number;
  /** On a "loading" step: a provider's retry, counted down to when the next attempt goes out. */
  retry?: { attempt: number; of: number; until: number };
  /** On a "video" step: what was looked at, in English for later turns, such as `Looked at v1 00:12.0-00:30.0 (8 frames).` */
  videoSeen?: string;
  /** On a "video" step: which frames were looked at, so the step can show them small. The pixels are fetched again, never stored. */
  videoFrames?: { hash: string; times: number[] };
  /** On an "image" step: what was asked and where the result is. Never the image's bytes. */
  image?: ImageStepInfo;
  /** On a "subagent" step: the child run's task, status, nested steps and summary. */
  subagent?: SubagentStepState;
}

export type ImageStatus = "loading-model" | "queued" | "generating" | "done" | "error" | "cancelled";

export interface ImageStepInfo {
  prompt: string;
  /** A few words the model named the picture with, shown on it. */
  title?: string;
  /** The picture's ID in the chat, such as img_2. */
  imageId?: string;
  status: ImageStatus;
  requestId?: string;
  /** Where the file was saved: the output folder, or a project the conversation works in. */
  location?: "created" | "project";
  workspaceId?: string;
  path?: string;
  filename?: string;
  width?: number;
  height?: number;
  seed?: number;
  model?: string;
  queuePosition?: number;
  /** When the job started, to count the seconds while it runs. */
  startedAt?: number;
  finishedAt?: number;
  /** Already in the reader's language, with a link to the article on it when there is one. */
  error?: string;
  /** The tracked picture this one started from, such as img_2. */
  reference?: string;
  /** The reference was asked for but the picture was drawn from the text alone. */
  referenceDropped?: boolean;
}

export interface ImageModelFile {
  role: string;
  filename: string;
  size: number;
  present: boolean;
  /** Bytes already fetched; the whole file once present. Absent on user-added files. */
  onDisk?: number;
}

export interface ImageModelEntry {
  id: string;
  name: string;
  variant: string;
  kind: "single" | "bundle";
  curated: boolean;
  installed: boolean;
  partial: boolean;
  size: number;
  /** Bytes of the download's files already on disk. Absent on user-added files. */
  onDiskBytes?: number;
  vramGB: number;
  defaults: { width: number; height: number; steps: number; cfgScale: number; maxSide?: number };
  license: string;
  licenseUrl: string;
  files: ImageModelFile[];
}

/** A shared file that no picture model needs, and the kinds of model it is for. */
export interface UnusedImageFile {
  filename: string;
  size: number;
  models: string[];
}

export interface ImageEngineStatus {
  success: boolean;
  release?: string;
  installed: boolean;
  runner: string | null;
  runners: string[];
  /** The macOS the image engine needs, when this Mac runs an older one. */
  needsMacos?: number | null;
  defaultRunner: string | null;
  model: string;
  models: ImageModelEntry[];
  ready: boolean;
  /** Whether a cloud model draws the pictures. */
  cloud?: boolean;
  server?: { running: boolean; model: string | null; busy: boolean; queued: number };
  error?: string;
}

/** What the main process sends while the image engine works; `requestId` is absent for downloads. */
export interface ImageProgress {
  requestId?: string;
  modelId?: string;
  /** The model list's name for a download it started, which its queue follows. */
  reference?: string;
  status:
    | ImageStatus
    | "engine-download"
    | "model-download"
    | "model-verify"
    | "model-done"
    | "configured";
  position?: number;
  percent?: number;
  completed?: number;
  total?: number;
  remainingSeconds?: number | null;
  phase?: string;
}

export interface ImageRequest {
  requestId: string;
  prompt: string;
  negativePrompt?: string;
  width?: number;
  height?: number;
  steps?: number;
  seed?: number;
  strength?: number;
  hires?: boolean;
  fitModel?: boolean;
  lora?: string[];
  model?: string;
  init?:
    | { kind: "attachment"; dataUrl: string }
    | { kind: "project"; workspaceId: string; path: string; optional?: boolean }
    | { kind: "created"; path: string };
  destination?:
    | { kind: "chat" }
    | { kind: "project"; workspaceId: string; path: string; chatId?: string; overwrite?: boolean };
}

export interface ImageResult {
  success: boolean;
  path?: string;
  filename?: string;
  width?: number;
  height?: number;
  seed?: number;
  model?: string;
  checkpointId?: number;
  created?: boolean;
  /** The starting picture shaped this one. */
  referenceUsed?: boolean;
  /** A starting picture was given but the model cannot use one or the file had gone, so only the text was drawn. */
  referenceDropped?: boolean;
  code?: string;
  /** Why a cloud model's provider failed (`E_CLOUD`), by the name a chat gives it. */
  kind?: string;
  error?: string;
  params?: Record<string, string>;
}

/** How far an approval goes: this call only, the rest of this task, or every time in this
 * workspace. "no" is a refusal of the call in front of the user. */
/** `sandbox` is the card's setup button: set the sandbox up, then run the command there. */
export type ApprovalAnswer = "once" | "task" | "workspace" | "no" | "sandbox";

/** One question the model asks the user: pick from the options, or write an answer. */
export interface QuestionItem {
  text: string;
  /** Empty means free text only. */
  options: string[];
  /** More than one option may be picked. */
  multiple: boolean;
}

/** A question card. It may carry follow-ups that the user steps through in the same card. */
export interface UserQuestion extends QuestionItem {
  id: string;
  more?: QuestionItem[];
}

/** What the user sent back for one question: the options picked and/or the words written. */
export interface QuestionAnswer {
  choices: string[];
  text: string;
}

/** The answers to a card: the first question's own, plus one per follow-up in order. */
export interface UserReply extends QuestionAnswer {
  more?: QuestionAnswer[];
}

export interface TurnMetrics {
  promptTokens: number;
  responseTokens: number;
  promptMs: number;
  responseMs: number;
  loadMs: number;
  totalMs: number;
  tokensPerSecond: number;
  timeToFirstTokenMs: number | null;
  contextWindow: number;
  model: string;
  gpuPercent: number | null;
  /** What the window held when the turn ended: the last pass's prompt and reply. */
  contextTokens?: number;
  /** What the prompt was spent on, measured on the last pass of the turn. */
  breakdown?: ContextBreakdown;
  /** One entry per request the turn made, so a long prompt that moved one request into a dearer tier prices right. */
  passUsage?: import("./stats/tokenUsage").TokenUsage[];
  /** Who answered, who pays and what it came to. Absent on replies from before costs were kept. */
  cost?: TurnCost;
}

/** The part of a recorded turn that is about money. */
export type TurnCost = Pick<
  MetricRow,
  | "providerId"
  | "kind"
  | "inputTokens"
  | "cacheReadTokens"
  | "cacheWriteTokens"
  | "outputTokens"
  | "reasoningTokens"
  | "costMicros"
  | "costSource"
  | "priceUpdatedAt"
>;

export interface RemoteDevice {
  id: string;
  name: string;
  pairedAt: number;
  lastSeen: number | null;
  online: boolean;
}

export interface RemoteStatus {
  /** The user's own relay, or empty for the default one. */
  relay: string;
  defaultRelay: string;
  enabled: boolean;
  running: boolean;
  connected: boolean;
  error: string;
  /** The QR code a phone scans, while a pairing is open. It stays once expired, so a new one can be offered. */
  pairing: { url: string; qrSvg: string; expiresAt: number } | null;
  devices: RemoteDevice[];
}

/** One request from a paired device, already decrypted. The window decides what it may do. */
export interface RemoteCall {
  deviceId: string;
  id: number;
  name: string;
  args: unknown;
}

export interface ApiServerStatus {
  success: boolean;
  enabled: boolean;
  port: number;
  /** What answers a request that asks for neither: the agent with web tools, or the model alone. */
  mode: "agent" | "model";
  running: boolean;
  baseUrl: string;
  /** Only while enabled. */
  key: string | null;
  /** Why a new key did not take the old one's place. Only in the answer to that. */
  keyError?: string;
  /** Why the last change was not saved. Only in the answer to that change. */
  saveError?: string;
  /** The saved settings cannot be read right now, so these are the last ones known. */
  settingsError?: string;
  error: string | null;
  settings: ApiSettings;
}

/** Sampling defaults for model mode. A key left out is not touched. */
export interface ApiSampling {
  temperature?: number;
  top_p?: number;
  top_k?: number;
  min_p?: number;
  repeat_penalty?: number;
  max_tokens?: number;
  seed?: number;
  overrideClient?: boolean;
}

/** A named set of sampling values a chat can switch to. */
export interface SamplingPreset extends Pick<ApiSampling, "temperature" | "top_p" | "top_k" | "min_p" | "repeat_penalty" | "seed"> {
  id: string;
  name: string;
}

/** What the API page sets besides the switch, port and mode. Saved checked, so values are already in range. */
export interface ApiLogEntry {
  time: number;
  method: string;
  path: string;
  model: string;
  mode: string;
  status: number;
  durationMs: number;
  promptTokens: number;
  completionTokens: number;
  client: string;
}

export interface ApiSettings {
  maxParallel: number;
  queueWaitSecs: number;
  requestTimeoutSecs: number;
  maxBodyMb: number;
  defaultModel: string;
  aliases: Record<string, string>;
  listCloudModels: boolean;
  agentWebTools: boolean;
  systemPrompt: string;
  sendReasoning: boolean;
  sampling: ApiSampling;
  extraEngineArgs: string;
  allowedOrigins: string[];
  ollamaNoKey: boolean;
  logRequests: boolean;
  logSize: number;
}

/** A change to the API setup. Fields left out keep their saved value, and a `null` in `sampling` clears that default. */
export interface ApiServerConfig extends Partial<Omit<ApiSettings, "sampling">> {
  enabled?: boolean;
  port?: number;
  mode?: "agent" | "model";
  sampling?: { [K in keyof ApiSampling]?: ApiSampling[K] | null };
}

/** A chat completion request as the main process has already checked it. */
export interface ApiCompletionRequest {
  model: string;
  messages: { role: "system" | "user" | "assistant"; content: string }[];
  stream: boolean;
}

export interface ApiCompletionResult {
  model: string;
  content: string;
  usage: { promptTokens: number; responseTokens: number };
  /** `length` when the reply was cut off before the model was done. */
  finishReason: "stop" | "length";
}

/** One finished turn, as the statistics page counts it. Never leaves this machine. */
/** How finely the store sums turns: hours until a week of data, days up to a month, months beyond. */
export type MetricUnit = "hour" | "day" | "month";

/** One model's turns in one local time bucket, summed by the store. */
export interface MetricGroup {
  /** "2026-12-02 14", "2026-12-02" or "2026-12". */
  bucket: string;
  model: string;
  providerId: string | null;
  kind: string | null;
  replies: number;
  promptTokens: number;
  responseTokens: number;
  inputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  outputTokens: number;
  reasoningTokens: number;
  /** The sum of the known costs, over `priced` turns. */
  costMicros: number | null;
  priced: number;
  estimated: boolean;
  /** The speed figures below count only turns that ran to the end: a stopped turn spent, but measured nothing. */
  timedReplies: number;
  timedTokens: number;
  responseMs: number;
  firstTokenMs: number;
  firstTokenCount: number;
}

export interface MetricSummary {
  unit: MetricUnit;
  /** The first turn in the range. */
  firstAt: number | null;
  /** The first turn ever kept. */
  recordedSince: number | null;
  chats: number;
  groups: MetricGroup[];
}

export interface MetricRow {
  recordedAt: number;
  workspaceId?: string | null;
  chatId?: string | null;
  model: string;
  promptTokens: number;
  responseTokens: number;
  /** Time spent generating, from the engine's own count. */
  responseMs: number;
  firstTokenMs: number | null;
  loadMs: number;
  /** Wall-clock time from sending to the reply being done, tools included. */
  taskMs: number;
  loops: number;
  tools: Record<string, number>;
  /** Which provider instance answered; absent for the built-in engine and for rows from before costs were kept. */
  providerId?: string | null;
  /** Who pays for the turn. Absent on old rows, which the statistics page prices from the model name. */
  kind?: "billed" | "account" | "local" | null;
  /** The token split, summed over the turn's passes. Null where the engine reported no split. */
  inputTokens?: number | null;
  cacheReadTokens?: number | null;
  cacheWriteTokens?: number | null;
  outputTokens?: number | null;
  reasoningTokens?: number | null;
  /** Whole micro-dollars, or null when no price was known. Never 0 for "unknown". */
  costMicros?: number | null;
  costSource?: "reported" | "table" | "estimated" | "unknown" | null;
  /** The price table's `generatedAt` the figure was worked out from. */
  priceUpdatedAt?: string | null;
  /** The user stopped the turn: it counts toward spend and the budget, never toward speed. */
  aborted?: boolean;
  /** Not a reply but a request beside one, such as the one for a chat's name: tokens and spend count, nothing else. */
  background?: boolean;
}

export type GitChangeKind =
  | "modified"
  | "added"
  | "deleted"
  | "renamed"
  | "untracked"
  | "conflicted";

export interface GitChange {
  /** Relative to the project folder, with forward slashes. */
  path: string;
  /** For a rename: where it was. */
  from?: string;
  kind: GitChangeKind;
  staged: boolean;
  unstaged: boolean;
}

export interface GithubCheck {
  id: number;
  name: string;
  status: string;
  conclusion: string | null;
  url: string;
  actions: boolean;
}

export interface GithubPrCard {
  number: number;
  title: string;
  url: string;
  /** `owner/name` of the repository it is in, which in a fork is the parent or the fork itself. */
  repo: string;
  state: string;
  draft: boolean;
  checks: GithubCheck[];
  /** Set when `checks` is not all of them, because GitHub refused some or there are too many. */
  unread?: string | null;
}

export interface GitStatus {
  success: boolean;
  /** Whether a git is installed at all. */
  available: boolean;
  isRepo: boolean;
  /** The project's folder is not where it was. */
  folderMissing?: boolean;
  branch?: string | null;
  detached?: boolean;
  upstream?: string | null;
  ahead?: number;
  behind?: number;
  files?: GitChange[];
  truncated?: boolean;
  counts?: Record<GitChangeKind, number>;
  error?: string;
}

export interface GitDiff {
  success: boolean;
  diff?: string;
  truncated?: boolean;
  staged?: boolean;
  /** Files the diff covers. */
  files?: number;
  /** Changed files left out because they hold credentials. */
  skipped?: number;
  /** Every changed file with its line counts, when the diff was cut. */
  changes?: GitFileChange[];
  error?: string;
}

/** One changed file. The counts are missing for a binary file and for one that was not counted. */
export interface GitFileChange {
  path: string;
  /** For a rename: where it was. */
  from?: string;
  kind: GitChangeKind;
  added?: number;
  removed?: number;
  binary?: boolean;
  submodule?: boolean;
  /** Its permissions before and after, when they changed. */
  modes?: [string, string];
  /** Its own patch. Missing when it is too long to come along with the others. */
  diff?: string;
}

/** What to list: one commit or the uncommitted work, and with a path that file alone, at any length. */
export interface GitChangesQuery {
  commit?: string;
  path?: string;
  from?: string;
  ignoreWhitespace?: boolean;
}

export interface GitChanges {
  success: boolean;
  files?: GitFileChange[];
  /** Changed files left out because they hold credentials. */
  skipped?: number;
  /** New files that are only named, because there are too many to read. */
  uncounted?: number;
  error?: string;
}

export interface GitCommit {
  hash: string;
  short: string;
  author: string;
  date: string;
  subject: string;
  /** Parent hashes; a merge has two or more. */
  parents?: string[];
  refs?: GitRef[];
}

export interface GitRef {
  name: string;
  /** "head" is the checked-out branch. */
  kind: "head" | "branch" | "remote" | "tag";
}

export interface GitLog {
  success: boolean;
  commits?: GitCommit[];
  error?: string;
}

export interface GitBranch {
  name: string;
  current: boolean;
  upstream?: string;
}

export interface GitBranches {
  success: boolean;
  branches?: GitBranch[];
  error?: string;
}

/** What stage, unstage, commit and checkout answer. */
export interface GitWrite {
  success: boolean;
  files?: number;
  error?: string;
}

/** The conversation being folded into notes, shown after the reply it followed. Kept once done, so
 * the user can see where the older messages went. */
export interface FoldMarker {
  status: "running" | "done";
  /** Roughly how many tokens of conversation went into the notes. */
  tokens: number;
  at: number;
}

export interface MessageVersion {
  content: string;
  thinkingContent?: string | null;
  textContent?: string;
  thoughtTime?: number;
  steps?: SearchStep[];
  metrics?: TurnMetrics | null;
  /** What the provider that wrote this reply needs back next turn; sent to that instance only. */
  provider_state?: ProviderState;
  /** The tool output this reply worked from, cut to fit, sent with it on later turns. */
  toolResults?: string[];
  /** What the SessionStart hooks said before this reply, sent again with every later turn. */
  startContext?: string;
  /** The turn ended in an error, described by `error`; content keeps only what was generated. */
  failed?: boolean;
  error?: string;
  errorKind?: TurnErrorKind;
  /** The user stopped this reply; what it had written is kept. */
  stopped?: boolean;
  /** The model's length limit ended this reply before it finished. */
  cut?: boolean;
  ending?: ReplyEnding;
  /** On a user message's earlier wording. */
  attachments?: Attachment[];
  /** The conversation that followed this version, put back when it is shown again. */
  tail?: Message[];
}

/** How a reply ended short of an answer: at the most the model may write at once, with the context window full, stopped
 * because it kept repeating itself, or with nothing written. */
export type ReplyEnding = "outputLimit" | "contextFull" | "repeating" | "nothing";

/** Why a turn failed, which decides what the failure offers. */
export type TurnErrorKind = "engine" | "memory" | "network" | "rate-limit" | "context" | "budget" | "unknown";

/** A message written while a turn ran, sent when it ends. */
export interface QueuedMessage {
  id: string;
  content: string;
  attachments?: Attachment[];
  /** The line as typed, when `content` is a command's expanded prompt. */
  typedText?: string;
  /** The agent policy resolved when the send was made, reapplied when it runs. */
  agent?: AgentTurn;
  /** The paired device that queued this message, if any. */
  deviceId?: string;
  /** It was queued with files in an earlier run, and they are still being read. */
  filesUnread?: true;
}

export interface Message {
  id: string;
  role: "user" | "assistant" | "system";
  content: string;
  /** The line as typed, shown in place of `content` when a command expanded it. */
  typedText?: string;
  thinkingContent?: string | null;
  textContent?: string;
  attachments?: Attachment[];
  thoughtTime?: number;
  steps?: SearchStep[];
  versions?: MessageVersion[];
  currentVersionIndex?: number;
  metrics?: TurnMetrics | null;
  fold?: FoldMarker;
  provider_state?: ProviderState;
  /** The tool output this reply worked from, cut to fit, sent with it on later turns. */
  toolResults?: string[];
  /** What the SessionStart hooks said before this reply, sent again with every later turn. */
  startContext?: string;
  /** The turn ended in an error, described by `error`; content keeps only what was generated. */
  failed?: boolean;
  error?: string;
  errorKind?: TurnErrorKind;
  /** The user stopped this reply; what it had written is kept. */
  stopped?: boolean;
  /** The model's length limit ended this reply before it finished. */
  cut?: boolean;
  /** Why the reply is short of an answer. Absent on a whole reply and on a cut one from an older version. */
  ending?: ReplyEnding;
  /** The app closed while this reply was being written. */
  interrupted?: boolean;
  /** A note the app sent for the user, such as background tasks ending: shown as a quiet line, not a bubble. */
  notice?: "tasks_ended" | "hook_note" | "skill_draft";
  /** On a "skill_draft" notice: what the offer is built from. */
  skillDraft?: SkillDraftSource;
  /** The conversation after the newest version, kept while an older version is shown. */
  tail?: Message[];
}

/** What a skill draft is written from: the user's ask and the tools the turn used, in order. */
export interface SkillDraftSource {
  chatId: string;
  /** The model that wrote the turn, which writes the draft. */
  model: string;
  ask: string;
  tools: string[];
}

/** The older conversation, folded into notes. `throughIndex` is exclusive, and this describes what
 * goes on the wire, not what the conversation is. */
export interface CompactionState {
  throughIndex: number;
  summary: string;
  updatedAt: number;
}


/** One field a server needs before it will run. */
export interface McpRequirement {
  key: string;
  label: string;
  secret?: boolean;
  required?: boolean;
  placeholder?: string;
  multiple?: boolean;
  /** What to enter and where it comes from, shown under the field. */
  hint?: string;
}

export interface McpCatalogueEntry {
  id: string;
  name: string;
  description: string;
  package: string;
  /** The package's own page on npm, which renders its README. */
  docs: string;
  /** The service the server talks to. Absent for a purely local one. */
  site?: string;
  args: string[];
  arguments?: McpRequirement[];
  env: McpRequirement[];
  /** Shown next to the switch when a server can do something irreversible. */
  caution?: string;
  source?: "registry" | "local";
  /** No longer offered. Listed only for someone who set it up, who can run it and delete it. */
  retired?: boolean;
  /** The program a local server runs, shown in place of a package. */
  command?: string;
}

/** A skill on disk, as it appears in the prompt: no body, just the offer. */
export interface ImportItem {
  key: string;
  source: "claude" | "codex";
  kind: "skill" | "memory" | "mcp" | "command" | "agent";
  id: string;
  name: string;
  description: string;
  clash: boolean;
  supported: boolean;
  note: string | null;
  needsKey: boolean;
  /** Imported before, and since then without its arguments or its key field. Importing puts them back. */
  restores?: boolean;
  /** A key was left out that Draggy has no field for. */
  leftOut?: boolean;
  suggested: string;
}

export interface ImportResult {
  key: string;
  status: "imported" | "skipped";
  reason: string | null;
  /** It has a field in the list of servers that waits for a key. */
  needsKey: boolean;
}

export interface InstalledSkill {
  id: string;
  name: string;
  description: string;
  /** A few words for the slash menu. */
  summary?: string;
  path: string;
  /** Shipped with Draggy, written by the user, or kept in the project. */
  source: "library" | "user" | "project";
  /** The library's grouping. Null for skills the user wrote. */
  category?: string | null;
  /** The side it is offered on. */
  surface?: "chat" | "code" | "both";
  enabled?: boolean;
  /** What it starts as before the user flips it. */
  defaultOn?: boolean;
  /** False when only a slash command may start it, never the model on its own. */
  modelInvocable?: boolean;
  /** Always on: the user cannot switch it off. Present only when true. */
  locked?: boolean;
}

export interface LoadedSkill extends InstalledSkill {
  body: string;
  /** Anything else in the skill's folder, relative to it: templates, references, examples. */
  files: string[];
}

/** One of the user's own skills, whole, for the editor. */
export interface OwnSkillText {
  description: string;
  body: string;
  /** The file as it was opened. Handed back on save, which refuses when the file has changed since. */
  text: string;
}

/** A server found in the registry rather than one Draggy ships. */
export interface RegistryEntry {
  id: string;
  name: string;
  description: string;
  source: "registry";
  docs?: string;
  package?: string;
  args?: string[];
  env?: McpRequirement[];
  url?: string;
  transport?: "http";
  remote?: boolean;
}

/** A shared `.draggy-recipe` file: a prompt template with its parameters, skills, MCP servers without keys, a mode
 * and a model tier. The Rust side checks every field both ways. */
export interface RecipeParameter {
  name: string;
  description?: string;
  default?: string;
}

export interface RecipeServer {
  name?: string;
  description?: string;
  package?: string;
  command?: string;
  args?: string[];
  url?: string;
  /** Names of the variables the server needs, never their values. */
  env?: string[];
}

export interface Recipe {
  draggyRecipe: 1;
  name: string;
  description?: string;
  prompt: string;
  parameters?: RecipeParameter[];
  skills?: string[];
  mcpServers?: Record<string, RecipeServer>;
  permissionMode?: "plan" | "ask";
  modelTier?: "weak" | "medium" | "strong";
}

export interface OpenedRecipe {
  success: boolean;
  error?: string;
  recipe?: Recipe;
  /** The parameter names the prompt uses, in order. */
  placeholders?: string[];
}

export interface McpServerConfig {
  enabled: boolean;
  env: Record<string, string>;
  arguments: Record<string, string | string[]>;
  /** Set when the server is somewhere else rather than a program on this machine. */
  url?: string;
  name?: string;
  package?: string;
  description?: string;
  docs?: string;
  source?: "registry" | "local";
  /** A program on this machine that is not an npm package, with its arguments and folder. */
  command?: string;
  args?: string[];
  cwd?: string;
  /** Whether this server may answer with an interface rather than with text. */
  apps?: boolean;
  /** What an import or the registry says a package server asks for: values to type in, and variables such as a key. */
  argumentsList?: McpRequirement[];
  envDeclarations?: McpRequirement[];
  /** Its saved keys could not be read, so `env` lacks them. Sent back with a save, it keeps them. */
  keysUnread?: boolean;
  /** Sent with a server that is being added, which is then never saved over another one. */
  isNew?: boolean;
  /** Its sign-in could not be saved and lasts until Draggy closes. */
  signInUnsaved?: boolean;
}

export interface McpToolDescription {
  name: string;
  qualifiedName: string;
  description: string;
  inputSchema: {
    type?: string;
    properties?: Record<
      string,
      { type?: string; description?: string; enum?: unknown[] }
    >;
    required?: string[];
  };
}

export interface McpServerState {
  id: string;
  status: string;
  error: string | null;
  tools: McpToolDescription[];
}

/** How much a turn may do on its own. A workspace holds one of these, and every tool call is
 * measured against it. `acceptEdits` cannot be picked: agent files may still narrow a chat to it, and settings from
 * before Smart hold it until smartMove.ts moves them. */
export type PermissionMode = "plan" | "ask" | "acceptEdits" | "smart" | "turbo" | "auto";

export type WorkspaceKind = "chat" | "project";

/** A theme that looks the same by day and by night. */
export type FixedTheme = "light" | "dark" | import("./app/themes").ColorThemeId;

/** What decides how the app looks: one theme, or the computer's choice between two. */
export type ThemeChoice = Pick<AppSettings, "theme" | "lightTheme" | "darkTheme">;

/** The settings a workspace may override. Everything else (the theme, the voice, the update
 * schedule) stays a property of the app, not of the work. */
export type WorkspaceOverrides = Partial<
  Pick<
    AppSettings,
    | "modelName"
    | "customInstructions"
    | "effort"
    | "webMode"
    | "libraryEnabled"
  >
> & {
  /** What a Chat project tells the model in each of its chats. */
  instructions?: string;
  /** The mode Code goes back to once the model can use tools again, saved when a model without tools moved it to Plan only. */
  planReturn?: PermissionMode;
  /** Set on a task project: the project it was made from and its worktree. */
  worktree?: { parentId: string; task: TaskWorktree };
};

/** What a turn runs with: the user's settings, and the instructions of the Chat project its chat is in. */
export type TurnSettings = AppSettings & { projectInstructions?: string };

/** A git worktree made for one task, on a branch of its own. */
export interface TaskWorktree {
  id: string;
  path: string;
  branch: string;
  baseBranch: string;
  baseCommit: string;
  /** The command that installs the project's dependencies, when one was recognised. */
  install?: string | null;
}

/** How merging a task back ended. */
export type WorktreeMergeOutcome =
  | { outcome: "merged"; commit: string }
  | { outcome: "nothing" }
  | { outcome: "conflicts"; files: string[] };

/** What a permission rule names: the start of a command, a file or folder, a tool by name, or a website. */
export type PermissionRuleKind = "command" | "path" | "tool" | "site";

/** A rule the user wrote in settings. Allow skips the question, deny refuses without one. With no
 * workspace it holds for every project. */
export interface PermissionRule {
  effect: "allow" | "deny";
  kind: PermissionRuleKind;
  value: string;
  workspaceId?: string;
}

/** A tool call the user has already agreed to, kept with its workspace. */
export interface WorkspaceGrant {
  tool: string;
  target?: string;
}

export interface Workspace {
  id: string;
  /** Empty for the default workspace, which the interface names itself. */
  name: string;
  kind: WorkspaceKind;
  /** The folder a project is about. Null for an ordinary chat workspace. */
  rootPath: string | null;
  permissionMode: PermissionMode;
  settings: WorkspaceOverrides;
  /** What the user has allowed here for good, rather than for one task. */
  grants: WorkspaceGrant[];
  createdAt: number;
  updatedAt: number;
}

import type { PlanItem } from "./plan/plan";
import type { ContextBreakdown } from "./agent/contextBreakdown";

export interface ChatSession {
  id: string;
  title: string;
  messages: Message[];
  /** Never written anywhere and dropped once left. No memory is read or kept for it. */
  temporary?: boolean;
  /** Set while the messages are only on disk: `messages` is empty and `messageCount` says how many there are. */
  unloaded?: true;
  messageCount?: number;
  /** On an unloaded chat, that its last reply failed. A loaded chat's messages say so themselves. */
  failed?: boolean;
  updatedAt: number;
  /** Which workspace it belongs to. Missing means the default one. */
  workspaceId?: string;
  /** What the model is working through, if it wrote a plan. */
  plan?: PlanItem[] | null;
  /** What the chat was last left on, restored when it is opened again. `noLimits` leaves Draggy's own content rules
   * out of its prompt; `limitedModel` is the local model it ran before No limits swapped in an unrestricted copy.
   * `knowsAuto` marks a level saved since Auto exists. */
  generation?: { model?: string; effort?: EffortLevel; knowsAuto?: boolean; noLimits?: boolean; limitedModel?: string; personaId?: string; preset?: string } | null;
  isGenerating: boolean;
  isOutOfContext?: boolean;
  /** The window numbers when the reply was cut. Not stored: a restart keeps only the flag. */
  outOfContextInfo?: { loaded: number; modelMax: number | null; used: number; canGrow: boolean };
  compaction?: CompactionState | null;
  /** Kept at the top of the sidebar. */
  pinned?: boolean;
  /** Finished while the user was elsewhere. */
  unread?: boolean;
  /** How much work the transcript shows. Missing means normal. */
  view?: import("./chat/transcriptView").TranscriptView;
  /** Dock panes, active tab and width for this session, kept until the app closes and never stored. */
  dock?: import("./app/dockLayout").DockLayout;
}

/** A chat as the database lists it: without its messages, unless the source has no way to leave them out. */
export type ListedChat = Omit<ChatSession, "messages" | "unloaded"> & { messages?: Message[] | null };

/** Chat fields the user sets, written without the transcript. A missing field is left as stored; null clears
 * `view`, `generation` and `plan`. */
export interface ChatMetaPatch {
  title?: string;
  pinned?: boolean;
  workspaceId?: string;
  view?: import("./chat/transcriptView").TranscriptView | null;
  generation?: ChatSession["generation"] | null;
  plan?: PlanItem[] | null;
}

/** A queued message as the database keeps it. */
export interface StoredQueueItem {
  id: string;
  content: string;
  attachments?: Attachment[];
  typedText?: string;
  agent?: AgentTurn;
}

/** A chat whose state Rust changed: its session, its queue, its unread notes, or any of them. */
export interface ChatStateEvent {
  chatId: string;
  /** The chat's write count; the window drops anything older than what it holds. */
  revision: number;
  session?: ChatSession;
  queue?: QueuedMessage[];
  steers?: string[];
}

export type SearchProvider =
  | "auto"
  | "duckduckgo"
  | "startpage"
  | "brave-html"
  | "ecosia"
  | "yahoo"
  | "bing"
  | "mojeek";

/** How the first-run setup ended. "adopted" is an existing install that never saw it. */
export type OnboardingPath = "local" | "provider" | "both" | "skipped";

/** The `draggy` link Settings makes on macOS and in the Linux AppImage. `moveApp`: macOS runs a copy from Downloads. */
export interface CliLinkStatus {
  state: "linked" | "free" | "taken" | "moveApp";
  link: string;
  onPath: boolean;
}

export interface OnboardingRecord {
  version: number;
  status: "in-progress" | "done";
  path?: OnboardingPath | "adopted";
  startedAt?: string;
  completedAt?: string;
}

/** A provider's failure by kind, as main names it; `providerMessage` is the provider's own words. */
export interface ProviderFailure {
  kind: string;
  status?: number;
  message?: string;
  providerMessage?: string;
  retryAfter?: number;
  /** The change failed because a key is still stored. */
  keyStays?: boolean;
}

export type ProviderCapability = "tools" | "vision" | "thinking";

export type RoutingMode = "flex" | "balanced" | "nitro" | "exacto" | "custom";
export type ServiceTier = "flex" | "standard" | "priority" | "ultrafast";
export type RoutingSort = "automatic" | "price" | "throughput" | "latency" | "exacto";
export type HostRule = "any" | "only" | "ignore" | "order";

/** How OpenRouter picks a host. The tier and the sort count only in Custom; each other mode sets both. */
export interface Routing {
  mode: RoutingMode;
  serviceTier: ServiceTier;
  sort: RoutingSort;
  /** Dollars per million tokens. */
  maxPriceIn?: number;
  maxPriceOut?: number;
  /** Tokens per second. */
  minThroughput?: number;
  /** Seconds. */
  maxLatency?: number;
  hostRule: HostRule;
  hosts: string[];
  allowFallbacks: boolean;
  requireParameters: boolean;
  quantizations: string[];
  zdr: boolean;
  allowTraining: boolean;
  distillable: boolean;
}

/** A model with its own set ignores the defaults. */
export interface RoutingRules {
  defaults: Routing;
  models?: Record<string, Routing>;
}

/** A company that serves models through OpenRouter. */
export interface RoutingHost {
  slug: string;
  name: string;
}

/** One provider the user set up, as main shows it: whether a key is stored, never the key. */
export interface ProviderInstance {
  id: string;
  type: string;
  label: string;
  name: string;
  kind: "cloud" | "local" | "account";
  protocol: string;
  baseUrl: string;
  enabled: boolean;
  pinnedModels: string[];
  /** Models that were listed once already, so an unticked one is not ticked again by itself. */
  seenModels?: string[];
  promptProfile: "auto" | "compact" | "full";
  modelOverrides: Record<string, Partial<Record<ProviderCapability, boolean>>>;
  headers?: Record<string, string>;
  hasKey: boolean;
  keyHint: string;
  needsKey: boolean;
  /** Curated models providers.json added after the user last chose theirs. */
  newModels: string[];
  /** OpenRouter only, once its rules were changed. */
  routing?: RoutingRules;
  /** Rules are stored that this version cannot read. They are kept, and only their privacy choices apply. */
  routingUnread?: boolean;
  /** Every stored key, listed once there is more than one or the first has a name. */
  keys?: ProviderKey[];
}

/** One stored key: its slot, its name and its last four characters. */
export interface ProviderKey {
  id: string;
  label: string;
  hint: string;
  active: boolean;
}

export interface ProviderCatalogEntry {
  id: string;
  name: string;
  kind: "cloud" | "local" | "account";
  protocol: string;
  /** Set on a plan and its API-key twin alike, so adding the vendor asks which way. */
  vendor: "openai" | "anthropic" | "google" | null;
  keyUrl: string | null;
  needsKey: boolean;
  /** False when it needs a key and this system has no keystore to keep one in. */
  available: boolean;
  baseUrl: string | null;
  editableBaseUrl: boolean;
  remote: boolean;
  /** Bytes an account's first sign-in fetches, while its runtime is not on disk yet. */
  download?: number | null;
}

export interface ProviderModel {
  id: string;
  /** `@instance/model`, the name every model request carries. */
  ref: string;
  /** The provider's own name for it, where it gives one ("Opus 5.5" for `opus`). */
  name?: string | null;
  contextLength: number | null;
  maxOutputTokens: number | null;
  capabilities: string[];
  /** The flags nobody has settled: neither the provider, nor the model's own answers, nor the user. */
  unknown?: string[];
  /** The thinking levels it takes, in the provider's names (`none` is off), or null where nobody named them. */
  efforts?: string[] | null;
  /** The level it runs at when none is asked for, where the provider names it. Shown, never sent. */
  defaultEffort?: string | null;
  /** With tools it answers without thinking on Auto, since its provider was seen to refuse the two together. */
  toolsStopAuto?: boolean;
  /** When its server last refused tools and answered without them, in the last day. */
  toolsRefusedAt?: number;
  /** Whether what it reads leaves this computer. */
  cloud: boolean;
  pinned: boolean;
  /** Left unticked when a provider is first added: not a chat model, or a dated snapshot of another listed id. */
  noise: boolean;
  /** Its provider takes tools from it only with thinking off, so a turn with tools does not think. */
  toolsStopThinking?: boolean;
  override: Partial<Record<ProviderCapability, boolean>> | null;
  /** Known to answer without thinking first, so a limit of a few tokens holds an answer. Missing means no. */
  answersAtOnce?: boolean;
}

export interface DiscoveredServer {
  type: string;
  name: string;
  port: number;
  baseUrl: string;
  /** It answered only a model listing, so it is named after the port's usual server or as a generic one. */
  guessed: boolean;
  /** It refused a request for want of a key, so adding it asks for one. */
  needsKey: boolean;
}

/** How far a local scan has got: ports checked out of the total, and servers found so far. */
export interface ScanProgress {
  checked: number;
  total: number;
  found: number;
}

/** One limit window of a subscription plan, as Claude Code or Codex reports it; `resetsAt` in epoch seconds. */
export interface AccountLimit {
  id: string;
  kind: "session" | "weekly" | "monthly";
  /** The model a weekly limit applies to, such as "Fable"; null for the plan-wide windows. */
  model: string | null;
  usedPercent: number;
  resetsAt: number | null;
  windowMins: number | null;
  /** Extra usage only: money spent and the cap, in minor units. */
  spend: { usedMinor: number; limitMinor: number; currency: string; exponent: number } | null;
}

export interface AccountStatus {
  signedIn: boolean;
  email?: string;
  plan?: string;
  limits?: AccountLimit[];
  /** The plan's limits could not be read this time. */
  limitsFailed?: boolean;
  cancelled?: boolean;
  error?: string | null;
  /** Signed in before through a route that no longer exists, so the account needs the new sign-in. */
}

export type AccountProgress =
  | { id: string; step: "installing"; percent: number }
  | { id: string; step: "browser"; url: string }
  | { id: string; step: "code"; url: string }
  | { id: string; step: "done" };

/** One step of a Heretic build: `done` and `total` count trials or bytes, `detail` is the step's last output line. */
export type HereticProgress = {
  stage: "tools" | "python" | "packages" | "converter" | "abliterate" | "convert" | "quantize" | "done";
  done?: number;
  total?: number;
  detail?: string;
};

type ProviderResult<T> = ({ success: true } & T) | { success: false; error: ProviderFailure };

export type Language = "en" | "fr" | "es" | "ru";

/** How hard a model reasons. Off sends no reasoning; each level above it asks for more. */
export type EffortLevel = "auto" | "off" | "low" | "medium" | "high" | "max";

/** A daily and a monthly cap in micro-dollars; null leaves that period unlimited. */
export interface BudgetLimits {
  dailyMicros: number | null;
  monthlyMicros: number | null;
}

/** Caps on what billed replies may cost. Reaching one stops new cloud sends until the user continues anyway. */
export interface BudgetSettings {
  enabled: boolean;
  global: BudgetLimits;
  /** Per provider instance id. */
  providers: Record<string, BudgetLimits>;
}

/** Where the price table and the exchange rates stand, as the main process last saw them. */
export interface PricingStatus {
  origin: "live" | "bundled" | "none";
  pricesGeneratedAt: string | null;
  priceCount: number;
  ratesDate: string | null;
  pricesAt: number | null;
  pricesError: string | null;
  ratesAt: number | null;
  ratesError: string | null;
}

/** Units of each currency for one US dollar. */
export interface ExchangeRates {
  base: "USD";
  date: string;
  fetchedAt: number;
  rates: Record<string, number>;
}

/** The sets of tools a sandbox image comes with: Minimal is the developer basics, Standard and Full add more. */
export type SandboxTierId = "minimal" | "standard" | "full";

/** What the agent's browser tools drive: WebView2 on Windows, a downloaded Chrome for Testing on macOS and Linux.
 * `unavailable` is a machine with no published build, or a Linux system where Chrome's sandbox cannot start. */
export type BrowserDriverStatus =
  | { state: "ready"; engine: "webview2" | "chrome-for-testing"; version: string | null }
  | ({ state: "missing" } & BrowserDriverSetup)
  | ({ state: "installing" } & BrowserDriverSetup)
  | { state: "unavailable"; reason: "arch" }
  | BrowserSandboxBlocked;

/** Chrome's sandbox cannot start here, named by its cause. `installed`: Chrome is installed and its launch found it. */
export interface BrowserSandboxBlocked {
  state: "unavailable";
  reason: "sandbox";
  cause: "appArmor" | "usernsOff" | "other";
  installed: boolean;
}

/** The pinned Chrome for Testing: its download and unpacked sizes in bytes, and the folder it goes in. */
export interface BrowserDriverSetup {
  version: string;
  bytes: number;
  diskBytes: number;
  platform: string;
  sha256: string;
  folder: string;
}

/** How far a Chrome for Testing install is, in bytes for the download and in the archive's own units for unpacking. */
export interface BrowserDriverProgress {
  phase: "download" | "extract";
  received: number;
  total: number;
}

/** How an install ended. `cancelled` is the user's own Cancel and not a failure. */
export interface BrowserDriverInstallResult {
  success: boolean;
  error?: "offline" | "cancelled" | "http" | "checksum" | "busy" | "failed";
  detail?: string;
}

/** One tier as the pin describes it, with no network call. */
export interface SandboxTierInfo {
  id: SandboxTierId;
  /** The Debian packages the image is built with. */
  packages: string[];
  /** The download for this computer, or null while the tier is not published for it. */
  downloadBytes: number | null;
  pinned: boolean;
}

/** Where the model's commands can run. `loading` until the main process answers; `macos` has no sandbox. Every other
 * state names the chosen tier, the one booted once ready, and all tiers. */
export type SandboxStatus = (
  | { state: "loading" }
  /** An Intel Mac, which has no sandbox. */
  | { state: "macos" }
  | { state: "ready" }
  /** `resume` on Windows: WSL's step ran, from the installer or the notice, and only the download is left. */
  | { state: "missing"; bytes: number; resume?: boolean }
  /** Windows: WSL is missing or too old. The installer sets it up, and the notice's button runs the same step. */
  | { state: "needsWsl"; reason: "noWsl" | "wslOld"; bytes: number }
  | {
      state: "unavailable";
      reason:
        | "arch"
        | "noKvm"
        | "kvmDenied"
        | "noHypervisor"
        | "noLauncher"
        | "launcherBlocked"
        | "noLibkrun"
        | "noZstd"
        | "noWsl"
        | "wslOld"
        | "noVirtualization"
        | "restartPending";
    }
  /** Windows: WSL answered with an error none of the reasons explain. */
  | { state: "failed"; error: string }
) & {
  selectedTier?: SandboxTierId;
  tier?: SandboxTierId | null;
  tiers?: SandboxTierInfo[];
  /** Where commands run. `ready` with Docker or SSH keeps the VM's own state in `vmState`. */
  backend?: SandboxBackend;
  /** Why the chosen backend cannot run a command now, so commands fall back to Draggy's own sandbox. */
  fallback?: string;
  vmState?: "ready" | "missing" | "needsWsl" | "unavailable" | "failed" | "macos";
};

/** Why a sandbox setup failed, as core names it; `sandboxFailureText` words each for people. */
export type SandboxSetupFailure =
  | { reason: "notPublished"; tier: SandboxTierId | null }
  | { reason: "offline" | "interrupted" | "other"; detail: string }
  | { reason: "server"; status: number; detail: string }
  | { reason: "mismatch"; file: string }
  /** Bytes; `needed` is 0 when the disk filled up and the size is not known. */
  | { reason: "diskFull"; needed: number; free: number };

/** Bytes received and in all, over every file of a setup. */
export interface SandboxProgress {
  received: number;
  total: number;
}

/** Bytes; null where the system does not say. */
export interface SandboxStorage {
  bytes: number | null;
  freeBytes: number | null;
}

/** Where commands run: Draggy's own sandbox, a Docker container or a host from `~/.ssh/config`. */
export type SandboxBackend = "vm" | "docker" | "ssh";

export interface SandboxBackendChoice {
  backend: SandboxBackend;
  /** Blank for the pinned image. */
  dockerImage?: string | null;
  sshHost?: string | null;
}

export interface SandboxBackendInfo {
  choice: SandboxBackendChoice;
  docker: { installed: boolean; ready: boolean; problem?: string | null; image: string; pinned: string };
  sshHosts: string[];
}

/** Why Draggy's own git does not run for a project, one case per reason core gives. */
export type SandboxGitOff =
  | { reason: "unpinned"; path: string }
  | { reason: "away"; path: string }
  | { reason: "unreadable"; file: string; error: string };

/** What a sandbox did to git in a project: repositories it made, ones whose config, hooks or attributes it changed,
 * and why Draggy's git is off. Nothing in it is ever deleted. */
export interface SandboxGitNotice {
  /** At most five paths across `planted` and `changed`; `more` counts the rest. */
  planted: string[];
  changed: string[];
  more: number;
  gitOff: SandboxGitOff | null;
}

export type VoiceInputMode = "hands-free" | "push-to-talk";

/** The local voice pack: what is on disk, what is still coming, and whether a session holds it. */
export interface LocalVoiceStatus {
  /** False on a processor the voice engine cannot run on; nothing is worth downloading then. */
  supported: boolean;
  installed: boolean;
  downloading: boolean;
  active: boolean;
  totalBytes: number;
  downloadedBytes: number;
  missingFiles: string[];
  voices: string[];
  defaultVoice: string;
  activeVoice: string;
  modelsDir: string;
}

export interface LocalVoiceDownloadProgress {
  file: string;
  loaded: number;
  total: number;
  percent: number;
  filesDone: number;
  filesTotal: number;
}

/** Where speech broke off, by what reached the listener rather than by what was synthesised. */
export interface LocalVoiceCutpoint {
  turnId: number;
  interrupted: boolean;
  interruptedAtS: number;
  spoken: string;
  unspoken: string;
  wordsHeard: number;
}

export interface LocalVoiceUtterance {
  text: string;
  durationS: number;
  transcribeMs: number;
  turnMs: number;
  /** How long before the event the voice began and stopped. */
  beganMsAgo: number;
  endedMsAgo: number;
  ended: boolean;
}

export type LocalVoiceHearingState = "listening" | "speech" | "checking_turn" | "transcribing";

export interface LocalVoiceTtsFrame {
  turnId: number;
  pcm: number[];
  sampleRate: number;
  sentenceIndex: number;
  durationS: number;
}

export interface LocalVoiceTtsDone {
  turnId: number;
  error?: string;
  totalDurationS: number;
}

/** A model that failed while listening. The conversation goes on without its answer. */
export interface LocalVoiceEngineFailure {
  stage: "voice_detection" | "end_of_turn" | "speech_to_text";
  kind: string;
}

/** The local CPU voice stack in Rust. Every `on*` returns a cleanup function. */
export interface LocalVoiceApi {
  status: () => Promise<LocalVoiceStatus>;
  download: () => Promise<{ success: boolean; error?: string; cancelled?: boolean }>;
  cancelDownload: () => Promise<{ success: boolean }>;
  open: (options?: { voice?: string }) => Promise<{
    success: boolean;
    sampleRate?: number;
    voices?: string[];
    activeVoice?: string;
    defaultVoice?: string;
    hearingThreads?: number;
    ttsThreads?: number;
    error?: string;
  }>;
  close: () => Promise<{ success: boolean }>;
  /** 32 ms of 16 kHz mono float samples, little-endian, as base64. */
  feed: (payload: {
    pcmBase64: string;
    assistantSpeaking: boolean;
    bargeInEnabled: boolean;
    pushToTalkActive?: boolean;
  }) => Promise<{ prob: number; speaking: boolean }>;
  /** `pending`: something said is still on its way to being an utterance. */
  commit: () => Promise<{ success: boolean; pending?: boolean }>;
  resetHearing: () => Promise<{ success: boolean }>;
  speakStart: (payload: { turnId: number; voice?: string; rate?: number }) => Promise<{ success: boolean; error?: string }>;
  speakPush: (payload: { turnId: number; text: string }) => Promise<{ success: boolean; error?: string }>;
  speakFlush: (payload: { turnId: number }) => Promise<{ success: boolean }>;
  speakStop: (payload: { turnId: number; playedS?: number; interrupted?: boolean }) => Promise<LocalVoiceCutpoint>;
  playbackProgress: (payload: { turnId: number; playedS: number; active: boolean }) => void;
  voices: () => Promise<{ voices: string[]; active: string; default: string }>;
  setVoice: (name: string) => Promise<{ success: boolean; voice?: string; previous?: string; error?: string }>;
  preview: (payload: { voice: string; text: string }) => Promise<{
    success: boolean;
    pcm?: number[];
    sampleRate?: number;
    error?: string;
  }>;
  onDownloadProgress: (callback: (progress: LocalVoiceDownloadProgress) => void) => () => void;
  onBargeIn: (callback: (cut: LocalVoiceCutpoint & { interrupted: true }) => void) => () => void;
  onUtterance: (callback: (utterance: LocalVoiceUtterance) => void) => () => void;
  onHearingState: (callback: (hearing: { state: LocalVoiceHearingState }) => void) => () => void;
  onTtsFrames: (callback: (frame: LocalVoiceTtsFrame) => void) => () => void;
  onTtsDone: (callback: (done: LocalVoiceTtsDone) => void) => () => void;
  onEngineFailed: (callback: (failure: LocalVoiceEngineFailure) => void) => () => void;
}

export type PersonaTool = "web" | "browser" | "library" | "memory";

/** A saved bundle a chat can be set to. An empty model or voice keeps the one in use. */
export interface Persona {
  id: string;
  name: string;
  instructions: string;
  model: string;
  /** A natural voice id, used in Talk. */
  voice: string;
  toolsOff: PersonaTool[];
}

/** A prompt the user saved, typed as /name. `{blank}` marks what to fill in. */
export interface SavedPrompt {
  name: string;
  body: string;
}

export interface AppSettings {
  savedPrompts: SavedPrompt[];
  /** User hooks run for every project, in list order. */
  hooks: import("./agent/hooks").HookEntry[];
  /** Scheduled routines. */
  routines: import("./routines/store").Routine[];
  /** Digest of each project hooks file the user trusted, keyed by project root. */
  hookTrust: Record<string, string>;
  /** "system" follows the operating system, and is what a new install starts on. */
  theme: FixedTheme | "system";
  /** The themes "system" switches between: the last light and the last dark one chosen. Light and Dark until then. */
  lightTheme?: FixedTheme;
  darkTheme?: FixedTheme;
  /** Backed-up theme packs and active pack id synced with sqlite settings. */
  themePacks?: import("./app/themePacks").ThemePackBackup;
  /** One of the seven accents in src/app/accent.ts. */
  accent: string;
  /** Interface text size in pixels, 7 to 16. All other text keeps its proportion to it. */
  textSize: number;
  language: Language;
  modelName: string;
  customInstructions: string[];
  personas?: Persona[];
  /** The level the composer is on now. A new chat starts from `defaultEffort`. */
  effort: EffortLevel;
  /** The level new chats start at. */
  defaultEffort: EffortLevel;
  /** Saved since Auto exists. Without it, Max was the old default and not a pick. */
  knowsAuto?: boolean;
  /** Where a new chat's thinking level starts: the default level, or where the last chat was left. */
  newChatStart: "defaults" | "last";
  /** Asks the model for a short name after a chat's first answer. */
  nameChats: boolean;
  /** Lets Chat use Max, the slowest level. Code always may. */
  allowMaxInChat: boolean;
  /** Lets a slow model (under 3 tokens per second) think; off by default because thinking multiplies the wait. */
  slowModelThinking: boolean;
  /** Memories go into every prompt and the model may save new ones. */
  memoryEnabled: boolean;
  /** The model saves interests, work and preferences on its own, not only when asked. */
  memoryProactive: boolean;
  /** Lets colibri route to cached experts when the true ones are on disk: faster, and answers may change. */
  colibriLossy: boolean;
  webMode: "on" | "off";
  /** Lets the agent hover, drag, scroll, pick options, wait and click by position in the browser pane. */
  browserActions?: boolean;
  /** Runs the scripts of a drawing in the chat, where the system allows it. */
  drawingScripts?: boolean;
  voiceName: string;
  /** Model that answers in Talk. Empty means automatic, which sizes a small conversational model to
   * the graphics card and downloads it on first use. */
  voiceModel: string;
  voiceEngine: "system" | "neural" | "cloud";
  neuralVoice: string;
  /** The provider (an OpenAI or Gemini provider id) a cloud voice speaks through, its voice and model. */
  cloudProvider: string;
  cloudVoice: string;
  cloudModel: string;
  voiceRate: number;
  /** How a turn is taken in the local voice mode: by talking, or by holding a key while talking. */
  voiceInputMode: VoiceInputMode;
  /** Breaths, sighs, hums and laughs in Talk, so the voice sounds like a person rather than a reader. */
  voiceSounds: boolean;
  /** Short chimes when Talk is ready or ends and when the microphone is muted. */
  interfaceSounds: boolean;
  searchProvider: SearchProvider;
  /** Set once when an upgrade removed a saved SearXNG address; the web search page says so until dismissed. */
  searxngRemoved?: boolean;
  /** Whether the model may call start_research itself. Off means it may not. */
  researchModelStart: boolean;
  /** The deepest research the model may plan. */
  researchMaxDepth: "quick" | "standard" | "deep";
  /** Off stops the model from starting child runs. Unset means on. */
  subagents?: boolean;
  /** Offer to write a skill after a long Code task. On unless false. */
  skillSuggestions?: boolean;
  /** Most child runs at once, 1 to 4. Unset means 2. Children that may edit always run alone. */
  subagentConcurrency?: number;
  /** Most child runs one parent turn may start, 4 to 32. Null or unset means no limit. */
  subagentTurnLimit?: number | null;
  /** Let a child that edits run in a git worktree of its own. Off unless true. */
  subagentWorktrees?: boolean;
  /** The No limits notice was read with "Don't show again" ticked. */
  noLimitsWarned?: boolean;
  /** Models a child run may be given by tier. Blank or unset runs the parent's model. */
  subagentModelWeak?: string;
  subagentModelMedium?: string;
  subagentModelStrong?: string;
  /** How long finished research is kept. */
  researchKeep: "forever" | "90" | "30";
  /** The model Code runs. Empty uses the chat model. */
  codeModel: string;
  /** Model that runs plan-mode turns. Blank means the active model. */
  planModel: string;
  /** Whether a local model's text tool calls are decoded against a grammar of the tools. Off reads them loosely. */
  constrainedToolCalls: boolean;
  /** Past this many extension tools, a turn declares only loaded ones and tool_search finds the rest. 0 never defers. */
  toolSearchThreshold?: number;
  /** Cloud model that folds a long conversation. Blank means the active model. */
  summaryModel: string;
  /** Local model for side jobs (summaries, the weak subagent tier) on a second engine. Blank keeps them on the main model. */
  auxModel?: string;
  /** Instructions for every project, kept apart from the chat ones. */
  codeInstructions: string[];
  codeEffort: EffortLevel;
  /** The level new code sessions start at. */
  codeDefaultEffort: EffortLevel;
  codeWebMode: "on" | "off";
  /** What a new project starts at. */
  codePermissionMode: PermissionMode;
  /** Allow and deny rules from the Permissions page. */
  permissionRules: PermissionRule[];
  libraryEnabled: boolean;
  embedModel: string;
  showMetrics: boolean;
  /** Whether a system notification calls the user back to a chat that is ready or waits for them. */
  answerNotices: boolean;
  /** Hold off system sleep while a reply or a routine is running. */
  keepAwake: boolean;
  /** The shell a new terminal opens. Empty leaves it to the login shell. */
  defaultShell?: string;
  /** Set once the user has flipped the speed line themselves. Until then it stays off, whatever an
   * older version saved. */
  metricsChosen?: boolean;
  /** Tokens of conversation before it is folded into notes. Null leaves it to Draggy, which folds
   * at a share of the window the model is loaded at. */
  compactLimit: number | null;
  /** When set, the model is always loaded at this context window instead of the automatic size. */
  fixedContextSize: number | "max" | null;
  /** "release" only offers x.x.x tags; "prerelease" offers everything including x.x.x-label. */
  /** The image model to draw with. Empty uses the first one installed. */
  imageModel: { source: "local" | "cloud"; provider?: string; model: string };
  /** The size images are drawn at, as width and height in pixels: "1024x1024". */
  imageResolution: string;
  budgets?: BudgetSettings;
  /** Fetch fresh prices and exchange rates in the background. */
  priceRefresh?: boolean;
  /** Install a found update at startup, and let the engine updater download and install builds. Checks run either way. */
  autoUpdate?: boolean;
  /** Take updates from the dev channel, built from main after app changes, instead of releases. Off unless turned on. */
  mainUpdates?: boolean;
  /** Commands in the sandbox may reach the internet. Off unless turned on. */
  sandboxNetwork?: boolean;
  /** ISO code the costs are shown in. They are stored in US dollars either way. */
  displayCurrency?: string;
  /** Models starred in the composer's model menu, by the name it picks, shared by Chat and Code. */
  favoriteModels?: string[];
  /** How much of a turn's work every chat shows. Unset until someone picks a view, which reads as Normal. */
  transcriptView?: import("./chat/transcriptView").TranscriptView;
  /** The panes picked in the right sidebar and not closed since, the last one picked at the end. */
  openPanes?: import("./app/rememberedPanes").ViewPane[];
  /** The right sidebar was put away and nothing was picked in it since. */
  dockHidden?: boolean;
  /** Which loop runs a turn: the renderer's, or the one in the app. Not in the Settings page; unset means "web". */
  agentRuntime?: "web" | "core";
  samplingPresets?: SamplingPreset[];
}

export interface ModelLocationCandidate {
  path: string;
  speed: "nvme" | "ssd" | "hdd" | "unknown";
  system: boolean;
  external: boolean;
  freeBytes: number;
  recommended: boolean;
}

export interface ModelLocationState {
  current: string;
  chosen: boolean;
  locked: boolean;
  candidates: ModelLocationCandidate[];
}

declare global {
  interface Window {
    draggy?: {
      /** A toast unless the window has focus. A click on it brings the window up and opens `chatId`, if one is given. */
      notifyDone: (title: string, body: string, chatId?: string) => Promise<{ shown: boolean }>;
      onNotifyOpen?: (callback: (chatId: string) => void) => Unsubscribe;
      /** A toast that shows even while the window has focus. */
      notifyShow: (title: string, body: string) => Promise<{ shown: boolean }>;
      /** Holds off idle sleep while `on`. */
      keepAwake?: (on: boolean) => Promise<{ held: boolean }>;
      /** The agent loop the app runs. Only the main window may call it. */
      agent?: {
        abort: (target: { runId?: string; chatId?: string }) => Promise<{ success: boolean; aborted?: boolean; error?: string }>;
        approve: (
          payload:
            | { approvalId: string; kind?: "tool"; answer: ApprovalAnswer }
            | { approvalId: string; kind: "research"; plan: import("./research/run").ResearchPlan | null },
        ) => Promise<{ success: boolean; resolved?: boolean; error?: string }>;
        answer: (payload: { questionId: string; reply: UserReply | null }) => Promise<{ success: boolean; resolved?: boolean; error?: string }>;
        /** Where commands run, for a turn that asked before a command. */
        sandbox: (payload: {
          requestId: string;
          place: import("./tools/registry").CommandSandbox | null;
          /** The window could not read it; the turn treats this as no answer. */
          failed?: boolean;
        }) => Promise<{ success: boolean; resolved?: boolean; error?: string }>;
        stopSubagent: (payload: { stepId: string }) => Promise<{ success: boolean; stopped?: boolean; error?: string }>;
        messageSubagent: (payload: { stepId: string; text: string }) => Promise<{ success: boolean; queued?: boolean; error?: string }>;
        onEvent: (callback: (event: import("./agent/coreBridge").CoreAgentEvent) => void) => (() => void) & { ready?: Promise<void> };
        /** One call of the task manager Rust runs under the "core" runtime. */
        /** `notRead` when the chat could not be read from storage, so Rust did nothing in it. */
        task: (command: import("./agent/coreTasks").CoreTaskCommand) => Promise<{ success: boolean; value?: unknown; error?: string; notRead?: boolean }>;
        /** The window's answer to what a turn asked of it on `agent:tasks`. */
        hostReply: (reply: { requestId: string; value?: unknown; error?: string }) => Promise<{ success: boolean; resolved?: boolean; error?: string }>;
        onTasks: (callback: (event: import("./agent/coreTasks").CoreTasksEvent) => void) => (() => void) & { ready?: Promise<void> };
      };
      remote: {
        status: () => Promise<RemoteStatus>;
        /** An empty relay address turns remote access off. */
        configure: (patch: { relay?: string; enabled?: boolean }) => Promise<RemoteStatus>;
        pairStart: () => Promise<RemoteStatus>;
        pairCancel: () => Promise<RemoteStatus>;
        revoke: (deviceId: string) => Promise<RemoteStatus>;
        revokeAll: () => Promise<RemoteStatus>;
        reply: (reply: { deviceId: string; id: number; value?: unknown; error?: string }) => Promise<{ success: boolean }>;
        /** An empty device id reaches every connected device. */
        push: (push: { deviceId: string; name: string; value: unknown }) => Promise<{ success: boolean }>;
        onCall: (callback: (call: RemoteCall) => void) => () => void;
        onStatus: (callback: (status: RemoteStatus) => void) => () => void;
      };
      tier: {
        catalog: (contextTokens?: number) => Promise<{ hardware: HardwareReport; models: CatalogModel[] }>;
        record: (sample: { tokPerSec: number; tokens: number }) => Promise<{ recorded: boolean }>;
        report: () => Promise<{ file: string }>;
      };
      hardware: {
        probe: () => Promise<HardwareReport>;
        benchmark: (volume: string, options?: { sizeGB?: number }) => Promise<{ ok: boolean; error?: string; detail?: string; diskKey?: string; benchmark?: DriveBenchmark }>;
        cancelBenchmark: () => Promise<unknown>;
        onBenchmarkProgress: (callback: (progress: { phase: string; done: number; total: number }) => void) => () => void;
      };
      largeModel: {
        plan: (repo: string) => Promise<{ success: boolean; error?: string; files?: number; totalBytes?: number; target?: { ok: boolean; volume?: string; reason?: string; needBytes: number } }>;
        download: (options: { repo: string; destDir?: string; bandwidthBps?: number }) => Promise<{ ok: boolean; error?: string; needBytes?: number; doneBytes?: number; destDir?: string }>;
        cancel: () => Promise<{ success: boolean }>;
        getMirrors: (modelId: string) => Promise<string[]>;
        setMirrors: (modelId: string, paths: string[]) => Promise<string[]>;
        onProgress: (callback: (progress: { repo: string; doneBytes: number; totalBytes: number; bytesPerSecond: number; etaSeconds: number | null; file: string | null }) => void) => () => void;
      };
      heretic: {
        build: (options: { repo: string; quant?: string; name?: string }) => Promise<{ success: boolean; filename?: string; cancelled?: boolean; error?: string }>;
        cancel: () => Promise<{ success: boolean }>;
        onProgress: (callback: (progress: HereticProgress) => void) => () => void;
      };
      risk: {
        status: () => Promise<{ supported: boolean; installed: boolean; loaded: boolean; size: number | null; model: string }>;
        install: () => Promise<{ success: boolean; error?: string }>;
        remove: () => Promise<{ success: boolean; error?: string }>;
        rate: (segment: string, shell: string | null) => Promise<{ success: boolean; band?: import("./agent/smart").Band; error?: string }>;
        onProgress: (callback: (progress: { done: number; total: number }) => void) => () => void;
      };
      /** Language servers on this computer, which check the files the agent changes. */
      repomap?: {
        tool: (workspaceId: string, name: string, args: Record<string, unknown>) => Promise<string>;
      };
      lsp?: {
        check: (
          workspaceId: string,
          paths: string[],
          options: { sandboxed: boolean; tool: boolean },
        ) => Promise<{ report: string | null; covered: boolean; answered: boolean; path?: string; error?: string }>;
        servers: () => Promise<LspServer[]>;
        settings: () => Promise<{ warnings: boolean }>;
        setWarnings: (on: boolean) => Promise<{ warnings: boolean }>;
      };
      aux: {
        route: (model: string) => Promise<import("./ai/auxEngine").AuxRoute>;
      };
      colibri: {
        status: () => Promise<{ installed: boolean; state: { current: string | null; previous: string | null; variant: string | null }; engine: { kind: string | null; running: boolean; port: number | null; model: string | null; slow?: boolean } }>;
        install: () => Promise<{ success: boolean; tag?: string; variant?: string; error?: string }>;
        rollback: () => Promise<{ tag: string | null }>;
        health: () => Promise<{ status: string | null; tiers: { vramExperts: number; ramExperts: number; diskExperts: number }; scheduler: { active: number; queued: number; capacity: number; completed: number } } | null>;
        start: (options: { modelDir: string; modelName?: string; modelId?: string; lossy?: boolean; plan: unknown }) => Promise<{ success: boolean; port?: number; baseUrl?: string; loadMs?: number; error?: string; kind?: string; params?: Record<string, string> }>;
        stop: () => Promise<{ success: boolean }>;
        onInstallProgress: (callback: (progress: { phase?: string; percent?: number; file?: string }) => void) => () => void;
        onLoadPhase: (callback: (phase: { phase: "engine" | "dense" | "experts" | "ready"; elapsedMs: number }) => void) => () => void;
      };
      getSystemSpecs: () => Promise<SystemSpecs>;
      checkInternet: () => Promise<boolean>;
      checkDiskSpace: () => Promise<number>;

      searchWeb: (query: string) => Promise<SearchResult[]>;
      searchWebDetailed: (query: string) => Promise<{
        results: SearchResult[];
        provider: string | null;
        tried: string[];
        /** "empty" means the web had nothing; "unavailable" means no provider answered, which is
         * temporary and says nothing about the subject. "blocked" means an engine refused with a block page. */
        status: "ok" | "empty" | "unavailable" | "blocked";
        cached?: boolean;
      }>;
      searchSource: (query: string, source: string) => Promise<{
        results: SearchResult[];
        provider: string | null;
        tried: string[];
        status: "ok" | "empty" | "unavailable";
      }>;
      setSearchConfig: (config: { searchProvider: string }) => Promise<{ success: boolean }>;
      /** Write-only keys for OpenAlex and GitHub; an empty key removes one, `kept` is false when no keystore holds
       * it past this run, and the status never carries any part of the key. */
      setServiceKey: (id: "openalex" | "github", key: string) => Promise<{ success: boolean; kept: boolean; error?: string }>;
      serviceKeyStatus: (id: "openalex" | "github") => Promise<{ hasKey: boolean; keystore: boolean }>;
      /** Where the key to the saved keys is kept. Every call answers null where Draggy uses no system keyring.
       * `unlock` and `use` may open the keyring's own window and wait for the user. */
      keyring: {
        status: () => Promise<KeyringStatus | null>;
        unlock: () => Promise<KeyringStatus | null>;
        use: (on: boolean) => Promise<KeyringStatus | null>;
        /** The saved keys were locked and are open now, whatever asked for them. */
        onOpened: (callback: () => void) => Unsubscribe;
      };
      readUrl: (url: string, page?: number) => Promise<{
        title: string;
        /** One page of Markdown, about 12,000 characters. */
        text: string;
        site?: string;
        author?: string;
        published?: string;
        modified?: string;
        language?: string;
        canonicalUrl?: string;
        /** Where the text came from, after redirects or a rescue. A page can't choose it, unlike `canonicalUrl`. */
        finalUrl?: string;
        snapshotHash?: string;
        pageCount?: number;
        page?: number;
        /** "Page 1 of 3" plus how to get the next page, worded for the model. Empty for a single page. */
        pageNote?: string;
        /** Set when the page could not be read rather than had no content. */
        blocked?: "human-verification" | "refused" | "unreachable";
        /** Why a refused or unreachable address failed, worded for the model. */
        reason?: string;
        url?: string;
        /** Set when a paywalled paper was read from an open-access copy instead. */
        oaRescue?: { provider: string; originalUrl: string; rescuedUrl: string; doi?: string | null };
      }>;

      browserNavigate: (url: string) => Promise<BrowserResult<{ title: string; url: string }>>;
      browserGetElements: () => Promise<BrowserResult<{ elements: BrowserElement[] }>>;
      browserClick: (
        target: number | string | null,
        options?: { x?: number; y?: number; button?: string; count?: number; modifiers?: string[] },
        caller?: BrowserCaller,
      ) => Promise<BrowserResult<{ title: string; url: string; changed?: string }>>;
      browserSnapshot: (options?: { scope?: string; more?: boolean }) => Promise<
        BrowserResult<{ title: string; url: string; text: string; total: number; omitted: number; note?: string }>
      >;
      browserScreenshot: (options?: { mode?: "viewport" | "full" | "element"; ref?: string; marks?: boolean }) => Promise<
        BrowserResult<{ data: string; width: number; height: number; scale?: number; cssWidth?: number; cssHeight?: number; url: string }>
      >;
      browserType: (
        target: number | string,
        text: string,
        options?: { clear?: boolean; submit?: boolean; slowly?: boolean },
        caller?: BrowserCaller,
      ) => Promise<BrowserResult<{ value?: string; landed?: boolean; changed?: string }>>;
      browserPressKey: (key: string, options?: { repeat?: number }, caller?: BrowserCaller) => Promise<BrowserResult<{ changed?: string }>>;
      browserHover: (target: string | { x: number; y: number }, caller?: BrowserCaller) => Promise<BrowserResult<{ changed?: string }>>;
      browserDrag: (
        from: string | { x: number; y: number },
        to: string | { x: number; y: number },
        caller?: BrowserCaller,
      ) => Promise<BrowserResult<{ changed?: string }>>;
      browserScroll: (options: { ref?: string; dx?: number; dy?: number; to?: "top" | "bottom" }, caller?: BrowserCaller) => Promise<
        BrowserResult<{ scroll: { y: number; max: number } }>
      >;
      browserSelectOption: (ref: string, choice: { value?: string; label?: string }, caller?: BrowserCaller) => Promise<
        BrowserResult<{ chosen: string; value: string; changed?: string }>
      >;
      browserWait: (options: { text?: string; url?: string; ms?: number; timeoutMs?: number }, caller?: BrowserCaller) => Promise<
        BrowserResult<{ waited: number }>
      >;
      browserHistory: (action: "back" | "forward" | "reload") => Promise<BrowserResult<{ title: string; url: string }>>;
      browserTabs: (
        action: "list" | "new" | "select" | "close",
        options?: { index?: number; url?: string },
      ) => Promise<BrowserResult<{ tabs: { index: number; active: boolean; title: string; url: string }[] }>>;
      browserTrace: (
        kind: "console" | "network",
        options?: { limit?: number; onlyFailed?: boolean },
      ) => Promise<BrowserResult<{ entries: Record<string, unknown>[] }>>;
      browserDialog: (action: "accept" | "dismiss", text?: string) => Promise<
        BrowserResult<{ answered: string; url: string; downloads?: { name: string; bytes: number }[] }>
      >;
      browserGetText: (options?: { ref?: string; selector?: string }) => Promise<
        BrowserResult<{ title: string; text: string; url: string }>
      >;
      browserClose: () => Promise<{ ok: true }>;

      createFile: (filename: string, content: string, chatId?: string) => Promise<{ success: boolean; filepath?: string; filename?: string; error?: string }>;
      /** Opens a file Draggy made, or one in that workspace's project; scripts and folders are only shown. */
      openFile: (
        filepath: string,
        workspaceId?: string,
      ) => Promise<
        | { success: true; revealed: boolean }
        | { success: false; reason: "missing" | "refused" | "notFile" | "failed"; error?: string }
      >;
      openCreatedFiles: () => Promise<string>;
      listCreatedFiles: () => Promise<{
        success: boolean;
        files: CreatedFile[];
        error?: string;
      }>;
      readCreatedFile: (filepath: string) => Promise<{
        success: boolean;
        text?: string;
        /** The whole file as base64, sent for Word files so they can be drawn as pages. */
        data?: string;
        truncated?: boolean;
        binary?: boolean;
        error?: string;
      }>;
      revealCreatedFile: (
        filepath: string,
      ) => Promise<{ success: boolean; error?: string }>;
      deleteCreatedFile: (
        filepath: string,
      ) => Promise<{ success: boolean; error?: string }>;
      readDocument: (
        filename: string,
        data: Uint8Array,
        /** `truncated` means only the start was read; the text ends by saying so. */
      ) => Promise<{ success: boolean; text?: string; truncated?: boolean; error?: string }>;
      media: {
        /** Finds a picture, a video or a sound under the rules of `files.read`; without a workspace among the created
         * files. `address` goes through draggyUrl, and is looked up again for every piece that is read. */
        open: (
          workspaceId: string | null,
          path: string,
        ) => Promise<{ success: true; address: string; path: string; bytes: number } | { success: false; error: string }>;
        /** Asks where to and writes a copy there. `data` is base64, for a picture that lies in a message. */
        save: (
          name: string,
          source: { workspaceId: string | null; path: string } | { hash: string } | { data: string },
        ) => Promise<{ success: true; saved: boolean } | { success: false; error: string }>;
      };

      video: {
        /** The Add files dialog, with every file on offer. */
        pick: () => Promise<VideoReply<{ files: { path: string; name: string; size: number }[] }>>;
        /** The bytes of a picked file of at most 25MB, as base64. */
        readPicked: (path: string) => Promise<VideoReply<{ data: string }>>;
        import: (
          path: string,
          name?: string,
        ) => Promise<VideoReply<{ hash: string; name: string; size: number; meta: VideoMeta }>>;
        /** A file by its path in the project folder; the code is `E_NOT_IN_PROJECT` when there is none. */
        importFromProject: (
          project: string,
          path: string,
        ) => Promise<VideoReply<{ hash: string; name: string; size: number; meta: VideoMeta }>>;
        importBytes: (
          name: string,
          bytes: Uint8Array,
        ) => Promise<VideoReply<{ hash: string; name: string; size: number; meta: VideoMeta }>>;
        /** Names the videos that only unsent messages hold, so deleting a chat does not remove them. */
        keep: (hashes: string[]) => Promise<VideoReply<object>>;
        /** Keeps a sound where the videos are. Nothing looks into it, so only one that played goes in. */
        importSound: (name: string, bytes: Uint8Array) => Promise<VideoReply<{ hash: string; name: string; size: number }>>;
        index: (hash: string) => Promise<VideoReply<{ state: VideoIndexState }>>;
        indexStatus: (hash: string) => Promise<VideoReply<{ state: VideoIndexState }>>;
        getIndex: (hash: string) => Promise<VideoReply<{ index: VideoIndex | null }>>;
        select: (
          hash: string,
          start: number,
          end: number,
          max: number,
        ) => Promise<VideoReply<{ shown: VideoSegment[]; skipped: number }>>;
        frame: (
          hash: string,
          timeS: number,
          maxSide?: number,
        ) => Promise<VideoReply<{ timeS: number; image: VideoImage }>>;
        frames: (
          hash: string,
          times: number[],
          options?: { maxSide?: number; grid?: boolean },
        ) => Promise<
          VideoReply<{
            frames?: { timeS: number; image: VideoImage }[];
            sheet?: VideoImage;
            cols?: number;
            times?: number[];
          }>
        >;
        /** One kept with the chats, or one an answer shows, by the address `media.open` gave for it. */
        poster: (video: { hash: string } | { address: string }) => Promise<VideoReply<{ meta: VideoMeta; image: VideoImage }>>;
        cancel: (hash: string) => Promise<VideoReply<{ cancelled: boolean }>>;
        onIndexProgress: (callback: (state: VideoIndexState) => void) => () => void;
      };

      /** A Hugging Face organization's avatar as a data URL, from the disk cache; `fetch` lets a miss ask the hub once. */
      orgAvatar: (org: string) => Promise<{ success: boolean; url?: string | null }>;
      searchModels: (query: string) => Promise<{
        success: boolean;
        models?: LibraryModel[];
        error?: string;
      }>;
      modelSize: (
        name: string,
        tag: string,
      ) => Promise<{ success: boolean; bytes?: number; error?: string }>;
      resolveModelUrl: (
        reference: string,
        options?: { includeDraft?: boolean },
      ) => Promise<{
        url: string;
        filename: string;
        size?: number;
        // Parts of a multi-part model or model + draft.
        parts?: { url: string; filename: string; size?: number }[];
        draft?: { url: string; filename: string; size?: number };
      } | null>;

      db: {
        loadChats: () => Promise<{ success: boolean; chats?: ListedChat[]; error?: string }>;
        /** One chat with its messages. Null when it is not stored. With `preview`, large attachments come empty and `attachmentsLeftOut` is true. */
        loadChat: (id: string, preview?: boolean) => Promise<{ success: boolean; chat?: ChatSession | null; attachmentsLeftOut?: boolean; error?: string }>;
        openNotice: () => Promise<{ key: "chatsNotLoaded" | "chatsSetAside" | "chatsSetAsideLost" | "chatsLocked" | "chatsNewerVersion" | "chatsNoAccess" | "chatsDiskFull"; values: Record<string, string> } | null>;
        /** The files that damaged lists were moved to, by the page that shows the list. */
        setAside: () => Promise<{ providers: string[]; mcp: string[]; settings: string[]; projects: string[]; apiServer: string[]; skills: string[] }>;
        saveChat: (session: unknown) => Promise<{ success: boolean; error?: string }>;
        /** Saves a chat's fields and the messages that changed. `stale` means nothing was written and the whole chat is due. */
        saveMessages: (save: ChangedMessagesSave) => Promise<{ success: boolean; stale?: boolean; error?: string }>;
        deleteChat: (id: string) => Promise<{ success: boolean; error?: string }>;
        /** Deletes these chats in one step: all of them, or none when it fails. */
        deleteChats: (ids: string[]) => Promise<{ success: boolean; error?: string }>;
        clearChats: () => Promise<{ success: boolean; error?: string }>;
        searchChats: (query: string) => Promise<{
          success: boolean;
          results?: ChatSearchHit[];
          error?: string;
        }>;
        get: (key: string) => Promise<{ success: boolean; value?: string | null; error?: string }>;
        set: (key: string, value: string) => Promise<{ success: boolean; error?: string }>;
        importSessions: (sessions: unknown[]) => Promise<{ success: boolean; imported?: number }>;
        stats: () => Promise<{ success: boolean; stats?: StorageStats }>;
      };
      /** The one writer of the agent's memories, shared with save_memory in Rust turns. */
      memory: {
        change: (request: {
          scope: import("./project/autoMemory").MemoryScope;
          workspaceId?: string;
          write: import("./project/autoMemory").MemoryWrite;
        }) => Promise<import("./project/autoMemory").MemoryReply>;
      };

      files: {
        list: (
          workspaceId: string,
          path?: string,
        ) => Promise<{
          success: boolean;
          path?: string;
          entries?: DirectoryEntry[];
          truncated?: boolean;
          error?: string;
        }>;
        read: (
          workspaceId: string,
          path: string,
        ) => Promise<{
          success: boolean;
          path?: string;
          text?: string;
          /** The text was read with losses, so it must not be written back. */
          notUtf8?: boolean;
          bytes?: number;
          isImage?: boolean;
          isMedia?: boolean;
          mime?: string;
          dataUrl?: string;
          error?: string;
        }>;
        /** Some lines of a text file, counted from one; all the rest without a count. `more`: other lines follow. */
        readLines: (
          workspaceId: string,
          path: string,
          start: number,
          count?: number,
        ) => Promise<{
          success: boolean;
          path?: string;
          text?: string;
          first?: number;
          last?: number;
          more?: boolean;
          error?: string;
        }>;
        write: (
          workspaceId: string,
          path: string,
          contents: string,
          chatId?: string,
        ) => Promise<FileWriteResult & { before?: string; after?: string }>;
        edit: (
          workspaceId: string,
          path: string,
          find: string,
          replace: string,
          expected?: number,
          chatId?: string,
        ) => Promise<
          FileWriteResult & { replaced?: number; before?: string; after?: string }
        >;
        move: (
          workspaceId: string,
          from: string,
          to: string,
          chatId?: string,
        ) => Promise<FileWriteResult & { from?: string }>;
        remove: (
          workspaceId: string,
          path: string,
          chatId?: string,
        ) => Promise<FileWriteResult>;
        search: (
          workspaceId: string,
          query: { name?: string; text?: string; limit?: number },
        ) => Promise<{
          success: boolean;
          hits?: FileSearchHit[];
          truncated?: boolean;
          error?: string;
        }>;
        /** Asks where to save and writes the text there, as `file`. `saved` is false when the user cancelled. */
        saveCopy: (name: string, text: string) => Promise<{ success: boolean; saved?: boolean; file?: string; error?: string }>;
        /** The blocked paths a call reaches by another name, such as a link, or the folder of one it holds. */
        blockedAliases?: (paths: string[], blocked: string[], root?: string) => Promise<string[][]>;
        /** What a command names and takes away, with its wildcards and folders looked up on the disk. */
        blockedInCommand?: (paths: CommandPaths, blocked: string[], root?: string) => Promise<CommandPaths>;
        /** Where paths really are when a link takes them out of the allowed ones that cover them. */
        ledOut?: (paths: string[], allowed: string[]) => Promise<string[]>;
        /** Opens a project file in its default app; a runnable file is revealed instead. */
        reveal: (workspaceId: string, path: string) => Promise<{ success: boolean; error?: string }>;
        checkpoints: (workspaceId: string) => Promise<{
          success: boolean;
          checkpoints?: Checkpoint[];
        }>;
        revert: (
          id: number,
        ) => Promise<{ success: boolean; path?: string; error?: string }>;
        /** Each change's hashes beside what its paths hold now. Rows already undone are missing. */
        checkpointStatus: (ids: number[]) => Promise<{ success: boolean; states?: CheckpointState[]; error?: string }>;
        /** The ids among these whose change can still be undone, read from the database alone. */
        checkpointsHeld: (ids: number[]) => Promise<{ success: boolean; held?: number[]; error?: string }>;
        /** Something wrote, moved, removed or restored a file in a workspace. */
        onChanged: (
          callback: (change: { workspaceId: string; path: string; from?: string }) => void,
        ) => Unsubscribe;
      };

      apiServer: {
        status: () => Promise<ApiServerStatus>;
        configure: (config: ApiServerConfig) => Promise<ApiServerStatus>;
        regenerateKey: () => Promise<ApiServerStatus>;
        log: () => Promise<ApiLogEntry[]>;
        clearLog: () => Promise<{ success: boolean }>;
        /** Tells the main process this window can answer requests. */
        ready: () => void;
        onRequest: (callback: (message: { id: string; request: ApiCompletionRequest; defaultModel?: string; webTools?: boolean }) => void) => Unsubscribe;
        onAbort: (callback: (id: string) => void) => Unsubscribe;
        /** A model-mode request needs its model loaded. */
        onPrepare: (callback: (message: { id: string; model: string; defaultModel?: string }) => void) => Unsubscribe;
        /** Answers `onPrepare` with the model that is loaded, or a message when it could not be. */
        prepared: (id: string, model: string, message?: string) => void;
        text: (id: string, text: string) => void;
        model: (id: string, model: string) => void;
        done: (id: string, result: ApiCompletionResult) => void;
        failed: (id: string, message: string) => void;
      };

      metrics: {
        record: (row: MetricRow) => Promise<{ success: boolean }>;
        /** Turns recorded since a time, newest first. */
        list: (since?: number) => Promise<{ success: boolean; rows?: MetricRow[] }>;
        /** Turns in `[since, until)` summed per model and local time bucket. */
        summary: (since: number, until: number) => Promise<{ success: boolean; summary?: MetricSummary | null }>;
        clear: () => Promise<{ success: boolean; removed?: number }>;
      };

      pricing: {
        /** The rate card replies are priced from: a refreshed copy when there is one, else the snapshot that ships. */
        table: () => Promise<{ success: boolean; table?: PriceTable; origin?: "live" | "bundled" }>;
        /** Turns the background refresh on or off. Off sends nothing on its own. */
        configure: (options: { automatic: boolean }) => Promise<{ success: boolean }>;
        /** The user asked for fresh prices and rates now. */
        refresh: () => Promise<{
          success: boolean;
          prices?: { ok: boolean; error?: string };
          rates?: { ok: boolean; error?: string };
          status?: PricingStatus;
        }>;
        status: () => Promise<{ success: boolean; status?: PricingStatus }>;
        /** Units of each currency per US dollar, or null before the first download. */
        rates: () => Promise<{ success: boolean; rates?: ExchangeRates | null }>;
        onUpdated: (callback: (status: PricingStatus) => void) => () => void;
      };

      git: {
        /** Where the project's repository stands. Hidden when git or the repository is absent. */
        status: (workspaceId: string) => Promise<GitStatus>;
        diff: (
          workspaceId: string,
          path?: string,
          staged?: boolean,
          untracked?: boolean,
          ignoreWhitespace?: boolean,
        ) => Promise<GitDiff>;
        /** Recent commits; `all` takes in every branch, for the graph. */
        log: (workspaceId: string, limit?: number, all?: boolean) => Promise<GitLog>;
        /** Every file changed since the last commit, staged or not, or by one commit. */
        changes: (workspaceId: string, query: GitChangesQuery) => Promise<GitChanges>;
        branches: (workspaceId: string) => Promise<GitBranches>;
        stage: (workspaceId: string, paths: string[]) => Promise<GitWrite>;
        unstage: (workspaceId: string, paths: string[]) => Promise<GitWrite>;
        commit: (workspaceId: string, message: string) => Promise<GitWrite & { hash?: string | null }>;
        checkout: (workspaceId: string, branch: string) => Promise<GitWrite & { branch?: string }>;
      };

      github: {
        /** One GitHub tool for the web loop, run by the Rust tool group. */
        tool: (workspaceId: string, name: string, args: Record<string, unknown>, approved?: string) => Promise<string>;
        /** Where a call that posts would post to, as the approval card names it. `others` when it may be someone else's. */
        destination: (workspaceId: string, name: string, args: Record<string, unknown>) => Promise<{ success: boolean; error?: string; target?: string | null; others?: boolean }>;
        pr: (workspaceId: string) => Promise<{ success: boolean; error?: string; pr?: GithubPrCard | null }>;
        ciLog: (workspaceId: string, repo: string, number: number) => Promise<{ success: boolean; error?: string; log?: string }>;
      };

      worktree: {
        /** Makes a task project in a new worktree of the project, locked to the session. */
        create: (
          parentId: string,
          label: string,
          session: string,
        ) => Promise<{ success: boolean; error?: string; workspace?: Workspace; task?: TaskWorktree }>;
        /** Everything the task changed since it started. */
        diff: (workspaceId: string) => Promise<{ success: boolean; error?: string; diff?: string; task?: TaskWorktree }>;
        merge: (
          workspaceId: string,
          mode: "squash" | "fastForward",
          message: string,
        ) => Promise<{ success: boolean; error?: string; result?: WorktreeMergeOutcome; parentId?: string }>;
        /** Whether the task holds work a discard would lose: files no commit holds, commits its base lacks. */
        pending: (workspaceId: string) => Promise<{ success: boolean; error?: string; pending?: { uncommitted: boolean; unmerged: boolean } }>;
        discard: (workspaceId: string) => Promise<{ success: boolean; error?: string; parentId?: string }>;
        lock: (workspaceId: string, session: string) => Promise<{ success: boolean; error?: string }>;
        release: (workspaceId: string, session: string) => Promise<{ success: boolean }>;
      };

      skills: {
        /** The user's skills, plus a project's own when one is named. */
        list: (
          workspaceId?: string,
        ) => Promise<{ success: boolean; skills?: InstalledSkill[]; /** Why the switches shown are not the saved ones. */ problem?: string }>;
        read: (
          workspaceId: string,
          id: string,
          options?: { enabledOnly?: boolean; file?: string },
        ) => Promise<{
          success: boolean;
          skill?: LoadedSkill;
          file?: { name: string; content: string };
          error?: string;
        }>;
        setEnabled: (id: string, enabled: boolean) => Promise<{ success: boolean; error?: string }>;
        diagnose?: (
          skills: InstalledSkill[],
          bodies?: Record<string, string>,
          usage?: Record<string, { count: number; lastUsedAt: number }>,
        ) => Promise<{ success: boolean; summary?: import("./skills/skillDoctor").SkillDoctorSummary; error?: string }>;
        forEditing: (id: string) => Promise<{ success: boolean; skill?: OwnSkillText; error?: string }>;
        /** Writes a new skill, or saves an existing one when `opened` carries the text it was opened with. */
        save: (skill: {
          name: string;
          description: string;
          body: string;
          opened?: string;
        }) => Promise<{ success: boolean; id?: string; error?: string }>;
        openFolder: () => Promise<string>;
      };

      import: {
        /** What Claude Code and Codex keep in the home folder. Never carries file contents or secrets. */
        scan: () => Promise<{ success: boolean; items?: ImportItem[]; error?: string }>;
        /** Copies the chosen items in. `memory` is the global instruction text for the caller to store. */
        apply: (request: { items: { key: string; rename?: string }[] }) => Promise<{
          success: boolean;
          results?: ImportResult[];
          memory?: string[];
          error?: string;
        }>;
      };

      workspaces: {
        list: () => Promise<{
          success: boolean;
          workspaces?: Workspace[];
          error?: string;
        }>;
        save: (workspace: Workspace) => Promise<{
          success: boolean;
          workspace?: Workspace;
          error?: string;
        }>;
        remove: (id: string) => Promise<{
          success: boolean;
          /** How many sessions went with the project. */
          deleted?: number;
          error?: string;
        }>;
        pickFolder: () => Promise<{
          success: boolean;
          path?: string;
          cancelled?: boolean;
        }>;
      };

      research?: {
        list: (workspaceId?: string) => Promise<{ success: boolean; runs?: import("./research/library").RunSummary[] }>;
        get: (id: string) => Promise<{ success: boolean; run?: import("./research/library").SavedRun | null }>;
        save: (run: import("./research/library").RunRecord) => Promise<{ success: boolean }>;
        remove: (id: string) => Promise<{ success: boolean }>;
        search: (
          query: string,
          options?: { runId?: string; limit?: number },
        ) => Promise<{ success: boolean; hits?: import("./research/library").RunHit[] }>;
        resumable: (workspaceId?: string) => Promise<{ success: boolean; runs?: import("./research/library").RunSummary[] }>;
        onRunUpdated: (callback: (update: import("./research/library").ResearchRunUpdate) => void) => Unsubscribe;
        session: import("./research/library").ResearchSessionApi;
      };

      /** The files kept with a project in Chat: copies in the app's data folder. */
      projectFiles: {
        /** `windowTokens` is the model's context, which decides how much of the files is sent whole. */
        list: (
          projectId: string,
          windowTokens: number,
        ) => Promise<{ success: boolean; files?: import("./project/projectFiles").ProjectFile[]; folder?: string; error?: string }>;
        add: (
          projectId: string,
          name: string,
          base64: string,
        ) => Promise<{ success: boolean; name?: string; refused?: import("./project/projectFiles").FileRefusal; error?: string }>;
        remove: (projectId: string, name: string) => Promise<{ success: boolean; error?: string }>;
        turn: (
          projectId: string,
          windowTokens: number,
        ) => Promise<{ success: boolean; files?: import("./project/projectFiles").ProjectFiles; error?: string }>;
      };

      library: {
        list: (
          workspaceId?: string,
        ) => Promise<{ success: boolean; sources?: LibrarySource[]; error?: string }>;
        stats: () => Promise<{ success: boolean; stats?: LibraryStats; error?: string }>;
        pickFolder: () => Promise<{ success: boolean; path?: string; cancelled?: boolean }>;
        index: (
          path: string,
          model: string,
          workspaceId?: string,
        ) => Promise<IndexResult>;
        remove: (id: number) => Promise<{ success: boolean }>;
        clear: () => Promise<{ success: boolean }>;
        search: (
          query: string,
          limit?: number,
          model?: string,
          options?: { source?: string; workspaceId?: string },
        ) => Promise<{
          success: boolean;
          results?: LibraryHit[];
          empty?: boolean;
          /** Set when a named folder matched no source, or matched several. */
          unknownSource?: boolean;
          /** The folders actually indexed, so the model can name a real one. */
          sources?: string[];
          error?: string;
        }>;
        onProgress: (callback: (progress: LibraryProgress) => void) => Unsubscribe;
        stack: () => Promise<{
          success: boolean;
          settings?: KnowledgeStack;
          keys?: { embedder: { hasKey: boolean }; store: { hasKey: boolean } };
          error?: string;
        }>;
        setStack: (
          settings: KnowledgeStack,
          keys: { embedder?: string; store?: string },
          model?: string,
        ) => Promise<{ success: boolean; rebuilt?: boolean; error?: string }>;
        passage: (id: number) => Promise<({ success: boolean; error?: string } & Partial<LibraryPassage>)>;
        open: (id: number) => Promise<{ success: boolean; error?: string }>;
      };

      chats: {
        /** Makes the chat's own folder if needed, and shows it in the file manager when asked. */
        folder: (chatId: string, open?: boolean) => Promise<{ success: boolean; path?: string; error?: string }>;
        /** Writes only the fields the patch names. `updated` is false when the chat is not stored. */
        patchMeta: (chatId: string, patch: ChatMetaPatch) => Promise<{ success: boolean; updated?: boolean; error?: string }>;
        /** Stores a chat unless one with its id is already stored, which is left as it is. */
        create: (chat: ChatSession) => Promise<{ success: boolean; created?: boolean; error?: string }>;
        /** Copies a stored chat up to a message into a new chat, as the window's fork does. */
        fork: (request: { chatId: string; index?: number; messageId?: string; newId: string; title: string }) => Promise<{
          success: boolean;
          chat?: ChatSession;
          /** The wording of the user message the fork started from. */
          draft?: string | null;
          error?: string;
        }>;
        /** Adds one message after the last. With a workspace, a chat that is not stored yet is created first. */
        appendMessage: (request: { chatId: string; workspaceId?: string; title?: string; message: Message }) => Promise<{
          success: boolean;
          appended?: boolean;
          error?: string;
        }>;
        /** Removes one notice message the user closed, leaving ordinary messages untouched. */
        dismissNotice: (chatId: string, messageId: string) => Promise<{ success: boolean; removed?: boolean; error?: string }>;
        /** Every stored queue by chat id. */
        loadQueues: () => Promise<{ success: boolean; queues?: Record<string, StoredQueueItem[]>; error?: string }>;
        /** Stores queues kept elsewhere, skipping chats that are gone or already have a stored queue. */
        importQueues: (queues: Record<string, StoredQueueItem[]>) => Promise<{ success: boolean; imported?: number; error?: string }>;
        /** The files attached to an unsent message. `gone` names those whose content is no longer stored. */
        loadDraftFiles: (draft: string) => Promise<{
          success: boolean;
          files?: (Attachment & { hash: string })[];
          gone?: string[];
          error?: string;
        }>;
        /** Replaces those files. One stored before needs only its hash; `unknown` asks for all contents again. */
        saveDraftFiles: (
          draft: string,
          files: (Omit<Attachment, "content"> & { content?: string; hash?: string })[],
        ) => Promise<{ success: boolean; hashes?: string[]; unknown?: boolean; error?: string }>;
        onState: (callback: (event: ChatStateEvent) => void) => () => void;
      };

      hooks: {
        /** Ends a running hook by its run id. */
        cancel: (runId: string) => Promise<{ cancelled: boolean }>;
        /** Runs one hook command on the host, in every mode, with its JSON payload on stdin. Never throws; a hook that
         * could not start comes back as `error`, naming the cause. */
        run: (
          workspaceId: string,
          runId: string,
          command: string,
          options: {
            chatId?: string;
            chatFolder?: boolean;
            payload: string;
            timeoutMs?: number;
            shell?: string;
            defaultShell?: string;
          },
        ) => Promise<{
          success: boolean;
          exitCode?: number | null;
          stdout?: string;
          stderr?: string;
          timedOut?: boolean;
          error?: string;
        }>;
      };

      sandbox: {
        /** Whether the sandbox (a VM on Linux, a WSL container on Windows) can run commands, and why not. `none` on macOS. */
        status: (options?: { fresh?: boolean; ask?: boolean }) => Promise<SandboxStatus>;
        /** The pinned image's name and Debian suite when it is the one set up here, otherwise null. */
        image: () => Promise<{ name: string; suite: string } | null>;
        /** Downloads and sets up the VM. Call it only after the user agreed to the download, or to resume that setup.
         * With `tier`, switches a set-up sandbox: the tier before keeps running until the new one is in place, and
         * stays when the download fails. */
        install: (tier?: SandboxTierId) => Promise<{ success: boolean; error?: string; failure?: SandboxSetupFailure; cancelled?: boolean }>;
        /** Stops the running download; `install` then answers `cancelled`. The check and unpack after it go on. */
        cancelInstall: () => Promise<{ success: boolean }>;
        /** How far the running download is. */
        onProgress: (callback: (progress: SandboxProgress) => void) => Unsubscribe;
        /** Deletes the downloaded sandbox and keeps the chosen tier. Call it only after the user confirmed. */
        remove: () => Promise<{ success: boolean; busy?: boolean; error?: string }>;
        /** The disk space the sandbox takes and what is free beside it. */
        storage: () => Promise<SandboxStorage>;
        /** Picks the tier the next install downloads, without downloading. A tier not published yet is refused. */
        setTier: (tier: SandboxTierId) => Promise<{ success: boolean; error?: string; failure?: SandboxSetupFailure }>;
        /** Windows: the installer's WSL step, behind the UAC prompt. `declined` when the user said No there. */
        installWsl: () => Promise<{ success: boolean; error?: string; declined?: boolean; offline?: boolean }>;
        /** Boots the VM of the chat's folder ahead of its first command. */
        prepare: (
          workspaceId: string,
          options: { chatId?: string; chatFolder?: boolean; vmNetwork?: boolean },
        ) => Promise<{
          success: boolean;
          error?: string;
          /** The project's file that leads to a git repository on another computer, when that is why. */
          gitAway?: string | null;
        }>;
        /** What a sandbox did to git in the chat's folder, whether or not its VM runs now. */
        gitNotice: (workspaceId: string, options: { chatId?: string; chatFolder?: boolean }) => Promise<SandboxGitNotice | null>;
        /** Where commands run, with what Docker and `~/.ssh/config` offer here. */
        backend: () => Promise<SandboxBackendInfo>;
        /** Saves where commands run. A bad image or a host missing from `~/.ssh/config` is refused. */
        setBackend: (choice: SandboxBackendChoice) => Promise<{ success: boolean; error?: string }>;
        /** Downloads the Docker image. Call it only after the user agreed to the download. */
        pullDocker: () => Promise<{ success: boolean; error?: string }>;
      };

      commands: {
        /** Runs a command in the workspace's own folder. The id lets it be stopped. */
        run: (
          workspaceId: string,
          runId: string,
          command: string,
          options?: {
            shell?: string;
            defaultShell?: string;
            timeoutMs?: number;
            /** The chat the command belongs to: its folder, environment and tasks carry over. */
            chatId?: string;
            /** Start it as a background task and return at once. */
            background?: boolean;
            /** Run in the sandbox. The main process ignores this for a chat folder, which is always boxed. */
            sandbox?: boolean;
            outsideSandbox?: boolean;
            /** One command as administrator, behind the Windows UAC prompt. YOLO only. */
            elevated?: boolean;
            /** A chat with no project: run in its own folder, in the sandbox, with the network off. */
            chatFolder?: boolean;
            /** The sandbox gets the network, through Draggy's proxy. */
            vmNetwork?: boolean;
          },
        ) => Promise<CommandResult>;
        cancel: (runId: string) => Promise<{ success: boolean }>;
        /** Moves a running foreground command to the background. */
        detach: (runId: string) => Promise<{ success: boolean; taskId?: string; error?: string }>;
        /** Forgets the folder and environment a chat's commands built up. */
        resetState: (chatId: string) => Promise<{ success: boolean }>;
        /** Where this chat's last command ended, or "" when it has run none. */
        folder?: (chatId: string) => Promise<string>;
        /** Output of a running command as it arrives. */
        onOutput: (callback: (event: { runId: string; chunk: string }) => void) => () => void;
        /** A command the core runtime started, for the terminal pane and the send-to-background shortcut. */
        onBlockStart: (callback: (event: { runId: string; command: string; shell: string | null; chatId: string }) => void) => () => void;
        /** How a command the core runtime ran ended. */
        onBlockEnd: (
          callback: (event: { runId: string; status: "done" | "failed" | "stopped" | "background"; exitCode: number | null; shell: string | null }) => void,
        ) => () => void;
      };

      tasks: {
        list: (chatId: string) => Promise<{ success: boolean; tasks?: BackgroundTask[] }>;
        output: (
          chatId: string,
          id: string,
          options?: { since?: number; tail?: number; grep?: string; max_chars?: number },
        ) => Promise<{ success: boolean; error?: string; task?: BackgroundTask; output?: string; truncated?: boolean; next?: number }>;
        wait: (
          chatId: string,
          id: string,
          options?: { seconds?: number; until?: string; waitId?: string },
        ) => Promise<{ success: boolean; error?: string; reason?: "ended" | "matched" | "timeout" | "aborted"; task?: BackgroundTask }>;
        abortWait: (waitId: string) => Promise<{ success: boolean }>;
        stop: (chatId: string, id: string) => Promise<{ success: boolean; error?: string; task?: BackgroundTask; alreadyEnded?: boolean }>;
        write: (chatId: string, id: string, data: string) => Promise<{ success: boolean; error?: string; task?: BackgroundTask }>;
        /** Keystrokes from the user's terminal view. No reply. */
        input: (chatId: string, id: string, data: string) => void;
        resize: (uid: string, cols: number, rows: number) => Promise<{ success: boolean }>;
        snapshot: (uid: string) => Promise<{ success: boolean; error?: string; task?: BackgroundTask; data?: string; total?: number }>;
        /** Tasks that ended since the model last looked; each is returned once. */
        takeInbox: (chatId: string) => Promise<{ success: boolean; items?: TaskInboxItem[] }>;
        hasRunning: (chatId: string) => Promise<{ success: boolean; running?: boolean }>;
        forget: (chatId: string) => Promise<{ success: boolean }>;
        onEvent: (callback: (event: TaskEvent) => void) => (() => void) & { ready?: Promise<unknown> };
      };

      shell: {
        /** The shells installed here; PowerShell and pwsh are one entry. */
        list: () => Promise<{ success: boolean; shells?: string[] }>;
        /** Opens an interactive shell in the workspace's folder. The id is minted by the main process. */
        open: (
          workspaceId: string,
          options?: { shell?: string; defaultShell?: string; cols?: number; rows?: number },
        ) => Promise<{ success: boolean; id?: string; shell?: string; notice?: string; unavailable?: boolean; error?: string }>;
        write: (id: string, data: string) => void;
        resize: (id: string, cols: number, rows: number) => Promise<{ success: boolean }>;
        close: (id: string) => Promise<{ success: boolean }>;
        /** The terminals with a program running in them. */
        busy?: () => Promise<string[]>;
        /** `ready` settles once the listener is in place, so a shell started after it loses no output. */
        onData: (callback: (event: { id: string; data: string }) => void) => (() => void) & { ready?: Promise<unknown> };
        onExit: (callback: (event: { id: string; exitCode: number }) => void) => (() => void) & { ready?: Promise<unknown> };
      };

      runner: {
        probe: () => Promise<RunnerProbe>;
      };

      updater: {
        state: () => Promise<UpdaterState>;
        /** `auto` is a check the user did not ask for: if it fails, a standing offer stays up, and the engine keeps its pace. */
        check: (options?: { auto?: boolean; main?: boolean }) => Promise<UpdaterState>;
        install: () => Promise<UpdaterState>;
        installEngine?: () => Promise<UpdaterState>;
        onState: (callback: (state: UpdaterState) => void) => Unsubscribe;
      };

      /** The startup splash, which hands over to this window once it has painted. */
      startup: {
        ready: () => Promise<void>;
      };

      browserBar: {
        action: (
          name: "back" | "forward" | "reload" | "stop" | "navigate" | "external" | "popout",
          value?: string,
        ) => Promise<{ success: boolean }>;
        setMenuOpen: (open: boolean) => Promise<{ success: boolean }>;
        setAdblock: (
          enabled: boolean,
        ) => Promise<{ success: boolean; enabled: boolean }>;
        onState: (callback: (state: BrowserBarState) => void) => Unsubscribe;
      };

      browserPane: {
        setBounds: (rect: { x: number; y: number; width: number; height: number }) => Promise<{ success: boolean }>;
        setVisible: (visible: boolean) => Promise<{ success: boolean }>;
        /** The pane left the dock: main stops a running agent step and quits the agent's browser. */
        closed: () => Promise<{ success: boolean }>;
        onOpen: (callback: () => void) => Unsubscribe;
        tabs: (action: BrowserTabAction, options?: { index?: number }) => Promise<{ success: boolean; tabs?: BrowserTabItem[] }>;
        onTabs: (callback: (tabs: BrowserTabItem[]) => void) => Unsubscribe;
      };

      browserAgent: {
        stop: () => Promise<{ success: boolean }>;
        /** Ends one acting step and takes its open question down. An answer that comes later does nothing. */
        stopStep: (stepId: string) => Promise<{ success: boolean }>;
        release: () => Promise<{ success: boolean }>;
        pause: () => Promise<{ success: boolean }>;
        resume: () => Promise<{ success: boolean }>;
        takeOver: () => Promise<{ success: boolean }>;
        sendInput: (input: BrowserAgentInput) => Promise<{ success: boolean }>;
        onState: (callback: (state: BrowserAgentState) => void) => Unsubscribe;
        onConsent: (callback: (event: BrowserConsentEvent) => void) => Unsubscribe;
        answerConsent: (id: string, choice: "once" | "session" | "deny") => Promise<{ success: boolean }>;
      };


      browserDriver: {
        status: () => Promise<BrowserDriverStatus>;
        /** Resolves when the install ends, which can take minutes. */
        install: () => Promise<BrowserDriverInstallResult>;
        cancel: () => Promise<{ success: boolean }>;
        remove: () => Promise<{ success: boolean; error?: string }>;
        onProgress: (callback: (progress: BrowserDriverProgress) => void) => Unsubscribe;
        /** A status the main process found without being asked, such as a launch that found no sandbox. */
        onStatus: (callback: (status: BrowserDriverStatus) => void) => Unsubscribe;
      };

      recipes: {
        /** Reads a recipe the user picks in an Open dialog. Not successful, with no error, when they cancel. */
        open: () => Promise<OpenedRecipe>;
        parse: (text: string) => Promise<OpenedRecipe>;
        render: (recipe: Recipe, values: Record<string, string>) => Promise<{ success: boolean; error?: string; prompt?: string }>;
        /** Writes a recipe through the Save dialog. Each server named is reduced to its public part first. */
        export: (request: {
          recipe: Recipe;
          servers?: Record<string, McpServerConfig>;
        }) => Promise<{ success: boolean; error?: string; saved?: boolean; file?: string }>;
      };

      mcp: {
        catalogue: () => Promise<{
          success: boolean;
          servers: McpCatalogueEntry[];
        }>;
        /** `success` is false when the list could not be read. An empty `config` says nothing then. */
        config: () => Promise<{ success: boolean; config: Record<string, McpServerConfig>; error?: string }>;
        save: (
          id: string,
          entry: McpServerConfig,
        ) => Promise<{ success: boolean; error?: string }>;
        /** `keyStays` when it failed because a key is still stored. `anyway` lets the server go without removing it. */
        forget: (id: string, anyway?: boolean) => Promise<{ success: boolean; error?: string; keyStays?: boolean }>;
        start: (
          id: string,
        ) => Promise<{ success: boolean; state?: McpServerState; error?: string }>;
        /** Asks a switched-on server whether it answers, and starts it when it is not up. No `state` for one that is off. */
        reach: (id: string) => Promise<{ success: boolean; state?: McpServerState; error?: string }>;
        stop: (id: string) => Promise<{ success: boolean }>;
        running: () => Promise<{ success: boolean; servers: McpServerState[] }>;
        /** The servers switched on, for the whole app. */
        enabled: () => Promise<{ success: boolean; ids?: string[]; error?: string }>;
        /** `state` is how the start of a server went that was switched on. */
        setEnabled: (id: string, enabled: boolean) => Promise<{ success: boolean; ids?: string[]; state?: McpServerState; error?: string }>;
        search: (query: string) => Promise<{
          success: boolean;
          entries?: RegistryEntry[];
          cached?: boolean;
          stale?: boolean;
          error?: string;
        }>;
        startEnabled: () => Promise<{ success: boolean; servers: McpServerState[]; error?: string }>;
        /** `state` comes with a server that is switched on, which starts again with the new sign-in. */
        signIn: (
          id: string,
        ) => Promise<{ success: boolean; state?: McpServerState; error?: string }>;
        signOut: (id: string) => Promise<{ success: boolean; error?: string }>;
        call: (
          serverId: string,
          toolName: string,
          args: Record<string, unknown>,
          correlationId?: string,
        ) => Promise<{
          success: boolean;
          text?: string;
          error?: string;
          app?: { uri: string; html: string };
        }>;
        onState: (
          callback: (state: { servers: McpServerState[] }) => void,
        ) => Unsubscribe;
      };

      widgets: {
        /** Puts a page where a frame can load it, once. `nonce` is what its scripts carry. */
        stage: (html: string, nonce: string) => Promise<{
          success: boolean;
          token?: string;
          url?: string;
          /** Why not. "too large" is the one a person can do something about. */
          reason?: string;
        }>;
        release: (token: string) => Promise<{ success: boolean }>;
      };

      cli: {
        /** Null where the installer puts `draggy` on PATH: Windows and the Linux packages. */
        status: () => Promise<CliLinkStatus | null>;
        /** On failure, `command` does the same by hand; no `error` means the password prompt was closed. */
        install: () => Promise<{ success: boolean; error?: string; command?: string }>;
        remove: () => Promise<{ success: boolean; error?: string; command?: string }>;
      };

      /** Where models are kept. Only setup changes it, while no model is there yet. */
      modelLocation: {
        state: () => Promise<ModelLocationState>;
        set: (path: string) => Promise<{ success: boolean; error?: string }>;
        pick: () => Promise<{ success: boolean; path?: string }>;
      };
      onboarding: {
        /** The plan main settled on at boot, and the record as stored now. */
        state: () => Promise<{ plan: "show" | "done"; record: OnboardingRecord | null }>;
        start: () => Promise<{ success: boolean; record: OnboardingRecord | null }>;
        complete: (path: OnboardingPath) => Promise<{ success: boolean; record?: OnboardingRecord; error?: string }>;
        /** Marks the setup as not done and relaunches into it. */
        reset: () => Promise<{ success: boolean }>;
      };

      tts: {
        providers: () => Promise<{
          providers: { id: string; name: string; configured: boolean; models: { id: string; voices: string[] }[] }[];
          consent: Record<string, string[]>;
        }>;
        grantConsent: (provider: string) => Promise<{ success: boolean; code?: string }>;
        revokeConsent: (provider: string) => Promise<{ success: boolean }>;
        speak: (
          turnId: number,
          request: { provider: string; text: string; voice?: string; model?: string },
        ) => Promise<{ success: boolean; code?: string; characters?: number; frames?: number }>;
        cancel: (turnId: number) => Promise<{ success: boolean }>;
        /** Returns a cleanup function. */
        onFrames: (callback: (frame: { turnId: number; pcm: Int16Array; sampleRate: number }) => void) => () => void;
      };

      voice: LocalVoiceApi;

      images: {
        cloudModels: () => Promise<CloudImageList>;
        cloudGenerate: (request: {
          provider: string;
          model: string;
          prompt: string;
          width?: number;
          height?: number;
        }) => Promise<{ success: boolean; dataUrl?: string; code?: string }>;
      };

      providers: {
        catalog: () => Promise<ProviderCatalogEntry[]>;
        list: () => Promise<ProviderInstance[]>;
        add: (input: { type: string; label?: string; baseUrl?: string; headers?: Record<string, string> }) => Promise<ProviderResult<{ instance: ProviderInstance }>>;
        update: (id: string, patch: Partial<Pick<ProviderInstance, "label" | "baseUrl" | "headers" | "enabled" | "pinnedModels" | "seenModels" | "promptProfile" | "modelOverrides" | "routing">> & { activeKey?: string }) => Promise<ProviderResult<{ instance: ProviderInstance }>>;
        /** `anyway` lets the provider go without removing a key that could not be removed. */
        remove: (id: string, anyway?: boolean) => Promise<ProviderResult<object>>;
        /** Write-only: an empty key removes it and switches the provider off. */
        setKey: (id: string, apiKey: string) => Promise<ProviderResult<{ instance: ProviderInstance }>>;
        addKey: (id: string, label: string, apiKey: string) => Promise<ProviderResult<{ instance: ProviderInstance }>>;
        removeKey: (id: string, slot: string) => Promise<ProviderResult<{ instance: ProviderInstance }>>;
        test: (id: string) => Promise<ProviderResult<{ count: number }>>;
        models: (id: string, options?: { refresh?: boolean }) => Promise<ProviderResult<{ models: ProviderModel[] }>>;
        /** Asks the servers that are on for their models in the background; `onModelsChanged` tells what is new. */
        refresh: () => Promise<void>;
        /** OpenRouter only: the hosts its routing rules can name. */
        hosts: (id: string) => Promise<ProviderResult<{ hosts: RoutingHost[] }>>;
        /** Forgets that the model, named `@instance/model`, refused this thinking level. */
        levelPicked: (model: string, level: EffortLevel) => Promise<ProviderResult<object>>;
        /** Loopback only; run when the Providers page opens or on Scan, never in the background. */
        /** `checked` counts the ports that were open; `silent` lists the usual ones that never answered. */
        scan: () => Promise<ProviderResult<{ servers: DiscoveredServer[]; checked: number; silent: number[] }>>;
        /** Hears after each port a running scan checks. */
        onScanProgress: (callback: (progress: ScanProgress) => void) => Unsubscribe;
        /** Through the vendor's own runtime and page; resolves once the browser sign-in ends either way. */
        accountSignIn: (id: string) => Promise<ProviderResult<{ status: AccountStatus }>>;
        accountCancel: (id: string) => Promise<ProviderResult<object>>;
        /** Write-only: the code Google shows goes to the runtime's stdin; false when no sign-in is waiting for one. */
        accountSubmitCode: (id: string, code: string) => Promise<ProviderResult<{ accepted: boolean }>>;
        accountSignOut: (id: string) => Promise<ProviderResult<object>>;
        /** Never downloads the runtime: one not installed yet answers signed out. */
        accountStatus: (id: string) => Promise<ProviderResult<{ status: AccountStatus }>>;
        /** A signed-in plan's limit windows; slower than the status, so read after it. */
        accountLimits: (id: string) => Promise<ProviderResult<Pick<AccountStatus, "limits" | "limitsFailed">>>;
        onAccountProgress: (callback: (progress: AccountProgress) => void) => Unsubscribe;
        onModelsChanged: (callback: (change: { id: string; added: string[] }) => void) => Unsubscribe;
      };

      appInfo: () => Promise<AppInfo>;
      /** Opens a web, mail or phone link outside the app, in the system browser or mail program. */
      openLink: (url: string) => Promise<void>;
      openLogs: () => Promise<string>;
      readLogs: (target: "debug" | "app" | "events", bytes?: number) => Promise<string>;
      /** The text without keys, the home folder and the person's name, as the diagnostics file has it. */
      scrubLogs: (text: string) => Promise<string>;
      getLogLevel: () => Promise<LogLevelState>;
      setLogLevel: (options: {
        level?: string;
        scopes?: string | string[];
        keep?: boolean;
        durationMs?: number;
      }) => Promise<LogLevelState>;
      diagnostics: {
        preview: (choices: DiagnosticsChoices) => Promise<{ name: string; size: number }[]>;
        export: (choices: DiagnosticsChoices) => Promise<{ saved: boolean; file?: string; bytes?: number; files?: number }>;
        crashNotice: () => Promise<{ show: boolean }>;
      };
      exportChat: (request: {
        defaultName: string;
        content: string;
        ext: "md" | "html" | "pdf" | "svg" | "png" | "wav" | "json";
      }) => Promise<{ saved: boolean; file?: string; bytes?: number }>;
      /** Saves one chat with its attachments and checkpoint list as a .draggy-session archive. */
      exportSession: (request: { chatId: string; defaultName: string }) => Promise<{ saved: boolean; file?: string; bytes?: number }>;
      /** The archive's chat.json for that chat as text, for a copy to the clipboard. */
      sessionJson: (request: { chatId: string }) => Promise<string>;
      /** Reads a .draggy-session archive the user picks into a new chat. Not imported when the user cancels or the file is refused. */
      importSession: (request: { workspaceId: string }) => Promise<{ imported: boolean; chat?: ChatSession; reason?: SessionImportRefusal }>;
      logEntry: (entry: LogEntry) => void;
      logBatch: (entries: LogEntry[]) => void;

      onDownloadProgress: (
        callback: (progress: DownloadProgressEvent) => void,
      ) => Unsubscribe;
      onBootModel: (callback: (model: string) => void) => Unsubscribe;
      /** The Settings page the splash handed over to, instead of a model. */
      onBootOpen?: (callback: (page: "providers") => void) => Unsubscribe;
      bootFinished: (model: string, open?: "providers") => void;
      quitApp: () => void;
      /** Runs before Draggy quits and storage closes; the quit waits for it, up to a few seconds. */
      onBeforeQuit: (handler: () => Promise<void> | void) => Unsubscribe;
      /** Runs what `onBeforeQuit` registered, for a reload, which loses the page as a quit does. */
      saveAll?: () => Promise<void>;
      /** The reload item of the macOS menu, pressed or clicked. */
      onReloadKey?: (callback: () => void) => Unsubscribe;
      /** The main page's zoom on macOS, 1 at 100%. */
      pageZoom?: () => Promise<number>;
      /** The main window was closed while the app runs on, as on a Mac. */
      onWindowClosed?: (callback: () => void) => Unsubscribe;

      terminal?: {
        spawn: (id: string, cwd?: string) => Promise<{ success: boolean; id: string; shell: string; error?: string }>;
        write: (id: string, data: string) => Promise<boolean>;
        kill: (id: string) => Promise<boolean>;
        onData: (callback: (payload: { id: string; data: string }) => void) => Unsubscribe;
        onExit: (callback: (payload: { id: string; code: number }) => void) => Unsubscribe;
      };

      sd?: {
        status: () => Promise<ImageEngineStatus>;
        configure: (options: { model: string; resolution?: string; cloud?: { provider: string; model: string } | null }) => Promise<{ success: boolean }>;
        setupEngine: () => Promise<{ success: boolean; runner?: string; kind?: string; error?: string; params?: Record<string, string> }>;
        downloadRepo: (reference: string) => Promise<{ success: boolean; cancelled?: boolean; error?: string }>;
        cancelDownload: (id: string) => Promise<{ success: boolean }>;
        deleteModel: (id: string) => Promise<{ success: boolean; error?: string }>;
        unusedParts: () => Promise<UnusedImageFile[]>;
        /** Moves these files to the trash. Resolves with the names of those that could not be moved. */
        removeUnusedParts: (filenames: string[]) => Promise<string[]>;
        generate: (request: ImageRequest) => Promise<ImageResult>;
        cancel: (requestId: string) => Promise<{ success: boolean }>;
        stop: () => Promise<{ success: boolean }>;
        onProgress: (callback: (progress: ImageProgress) => void) => Unsubscribe;
      };

      gguf?: {
        status: () => Promise<{
          running: boolean;
          port: number;
          model: string | null;
          contextSize: number;
          baseUrl: string;
          hasBinary: boolean;
          ready: boolean;
          /** A server is up, or coming up, and not ready to answer yet. */
          loading?: boolean;
          runnerType?: string;
          engineBuild?: string | null;
          modelsDir?: string;
        }>;
        setupEngine: () => Promise<{ success: boolean; runnerType?: string; error?: string; cause?: string }>;
        start: (options: {
          modelPath: string;
          contextSize?: number;
          /** The window was fixed by the user: load exactly this, never rounded up. */
          exactContext?: boolean;
          gpuLayers?: number;
          port?: number;
        }) => Promise<{
          success: boolean;
          port?: number;
          error?: string;
          alreadyRunning?: boolean;
          /** The window the model is actually loaded at, which can exceed the one asked for. */
          contextSize?: number;
          /** The engine could not read the model's image projector, so the model runs without vision. */
          projectorRefused?: boolean;
          /** Which failure this is, so the reader is told in their own language. */
          kind?: string;
          params?: Record<string, string>;
        }>;
        stop: () => Promise<{ success: boolean }>;
        listModels: () => Promise<{
          name: string;
          filename: string;
          size: number;
          path: string;
          architecture: string;
          contextLength: number | null;
          blockCount: number | null;
          fileType: number | null;
          /** Base model repo ids from the header (`org/name`), nearest first. */
          baseModels?: string[];
          /** From the chat template: tools and completion for all, thinking where the template has it. */
          capabilities?: string[];
        }[]>;
        /** Downloads that stopped partway and split models with files missing, by the name of their first file, with what
         * they take on the disk. One that is running is left out. */
        listUnfinished: () => Promise<{ filename: string; size: number }[]>;
        /** Deletes what an unfinished download has on disk; an installed copy stays. */
        removeUnfinished: (filename: string) => Promise<{ success: boolean }>;
        deleteModel: (filename: string) => Promise<boolean>;
        /** `hold` keeps the finished file aside until `installModel` puts all of a model's files in place. */
        downloadModel: (options: { url: string; filename: string; hold?: boolean; cid?: string }) => Promise<{
          success: boolean;
          path?: string;
          filename?: string;
          cancelled?: boolean;
        }>;
        installModel: (filenames: string[]) => Promise<{ success: boolean }>;
        cancelDownload: (filename: string) => Promise<{ success: boolean }>;
        onProgress: (callback: (progress: {
          phase: "preparing" | "downloading" | "done";
          completed: number;
          total: number;
          percent: number;
          remainingSeconds?: number | null;
          /** The file this event is for; downloads run side by side and share one channel. */
          label?: string;
        }) => void) => Unsubscribe;
        /** The phase a model start is in, from the engine's own reports, and "ended" once it is over. */
        onStage: (callback: (stage: import("./chat/modelLoad").ModelLoadEvent) => void) => Unsubscribe;
      };
    };
  }
}

/** A language server the app looks for on PATH, and whether it was found. */
export interface LspServer {
  id: string;
  program: string;
  extensions: string[];
  path: string | null;
  runsProjectCode: boolean;
}
