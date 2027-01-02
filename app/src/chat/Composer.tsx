import { useProviderGroups } from "../providers/modelOptions";
import React, { useContext, useEffect, useEffectEvent, useId, useLayoutEffect, useRef, useState } from "react";
import { WorkTab } from "./WorkTab";
import { EffortBackdropPixel } from "./EffortBackdropPixel";
import { EffortPixelControl } from "./EffortPixelControl";
import { autoLevel } from "./useEffortLevel";
import { TOOL_BUTTON } from "./toolButton";
import { WebSwitch } from "./WebSwitch";
import ContextWheel from "./ContextWheel";
import PermissionPicker from "./PermissionPicker";
import PersonaPicker from "./PersonaPicker";
import { personaIdOf, usePendingPersonas } from "./personas";
import ModelChoices, { type GivenModels } from "../providers/ModelChoices";
import { toggleFavoriteModel } from "../providers/favoriteModels";
import RemoteFilesNotice from "../providers/RemoteFilesNotice";
import StarNotice from "./StarNotice";
import { ProviderIcon } from "../providers/ProviderIcon";
import { modelLogo } from "../providers/modelLogo";
import { RoutingModes } from "../providers/RoutingModes";
import { ROUTED_PROVIDER } from "../providers/routing";
import Logo from "../Logo";
import { displayModelName, forceCapability, modelLabel, type ForcedCapability } from "../llama";
import { ConfirmDialog } from "../settings/Controls";
import { isRemote } from "../ai/providers";
import { isUnrestricted } from "../noLimits/variants";
import { useSlowModel } from "./useSlowModel";
import { useRoomForName } from "./useRoomForName";
import { bareCommand, chipSegments, parseSlashArgument } from "./slashCommands";
import { useTypeAnywhere } from "./typeAnywhere";
import { FILL_EVENT, RESTORE_EVENT, insertMention, mentionAt, restoreToComposer, useMentionHits, type Mention } from "./mentions";
import type { MicState } from "./useChatSession";
import { ImagePreview, ReadingTile } from "../ui/ImagePreview";
import { Chip, Icon, IconButton, Menu, Popover, type MenuEntry } from "../ui";
import { QueueCard, type SendMode } from "./QueueCard";
import { ComposerQueueContext, typedLine } from "./composerQueue";
import { EnterSendsContext } from "./enterSendsContext";
import { canSee } from "../modelKinds";
import { UnseenPhotos } from "./UnseenPhotos";
import { VideoTile } from "./VideoAttachment";
import { PastedCard } from "./PastedCard";
import { isPasted } from "./pastedText";
import { replaceSelection } from "./replaceSelection";
import { videoRefOf } from "./videoRef";
import { SoundTile } from "./SoundAttachment";
import { attachmentItem } from "../media/mediaItem";
import { ChatMediaContext, MediaViewerContext } from "../media/openMedia";
import { soundRefOf } from "./soundRef";
import { useWordsToDecide, useWritingWords } from "./soundWords";
import type { FileBeingRead } from "./composerDrafts";
import type { ModelInfo } from "../llama";
import type { ContextWindowView } from "../agent/contextBreakdown";
import type { CompactOutcome } from "../agent/taskManager";
import type { OpenSettings } from "../settings/pages";
import type { SmartState } from "../app/riskModel";
import { MicWave } from "./MicWave";
import type {
    AppSettings,
    Attachment,
    ChatSession,
    PermissionMode,
    ProviderInstance,
} from "../types";
import { effectiveEffort, nextEffort, supportedEfforts } from "../ai/effort";
import { composing, isTab, keyLabel, letterKey, modHeld } from "../ui/shortcuts";
import { useUnfinished } from "../reload/unfinished";

const MAX_INPUT_HEIGHT = 200;
/** A short window caps the field sooner, so the buttons under it stay in view. */
const inputCap = () => Math.min(MAX_INPUT_HEIGHT, window.innerHeight / 4);
/** Space kept above and below a list that opens over the composer. */
const LIST_GAP = 16;
/** In Chat the context wheel joins the row once the window is half full. */
const CHAT_CONTEXT_SHOWN_AT = 50;

/** Grows the field with its text, up to the cap, and preserves scroll position. */
function fitHeight(field: HTMLTextAreaElement) {
    const prevScroll = field.scrollTop;
    const shell = field.parentElement!;
    // Held at its height while the field is measured, or the transcript above grows for a moment and loses its place.
    shell.style.minHeight = `${shell.offsetHeight}px`;
    field.style.height = "auto";
    const nextHeight = Math.min(field.scrollHeight, inputCap());
    field.style.height = `${nextHeight}px`;
    field.style.overflowY = field.scrollHeight > inputCap() ? "auto" : "hidden";
    field.scrollTop = prevScroll;
    shell.style.minHeight = "";
}

// eslint-disable-next-line no-control-regex
const INVISIBLE_CONTROL_RE = /[\x00-\x08\x0B\x0C\x0E-\x1F\x7F-\x9F]/g;

/** Text without its invisible control characters. U+FFFD stays: it is a visible sign the writer may have meant. */
const withoutControlChars = (text: string): string => text.replace(INVISIBLE_CONTROL_RE, "");

/** "seeing-model" is the model menu narrowed to the models that can see. */
type OpenMenu = "permission" | "model" | "seeing-model" | null;

/** A click on a feature the model was detected without, held until the user answers. */
interface ForceRequest {
    model: string;
    capability: ForcedCapability;
    carryOn: () => void;
}

/** What the box is told on the page of a paired device, where there is no app to ask and no settings to open. */
export interface ComposerRemote {
    /** The models the computer listed. */
    models: GivenModels;
    /** Turns a capability on or off there, then carries on with what waited for it. */
    force: (model: string, capability: ForcedCapability, on: boolean, carryOn?: () => void) => void;
    commandsOutside: boolean;
    smart: SmartState;
}

export interface ComposerProps {
    model: string;
    chat: ChatSession;
    surface: "chat" | "code";
    settings: AppSettings;
    unavailable?: string;
    input: string;
    setInput: React.Dispatch<React.SetStateAction<string>>;
    attachedFiles: Attachment[];
    /** Files that are still being read or copied. */
    reading: FileBeingRead[];
    remarks: number;
    fileErrors: string[];
    /** Files that were not taken, each until the message goes or the person closes it. */
    refusedFiles: string[];
    dismissRefused: (message: string) => void;
    notice: string | null;
    micState: MicState;
    micAnalyser?: AnalyserNode | null;
    micDetail: string;
    slashMatches: Array<{ id: string; label: string; description?: string; badge?: string }>;
    /** Turns a "/name args" line into the command's prompt. Identity when not given. */
    expandCommands?: (text: string) => string;
    activeSlashIndex: number;
    modelInfo: ModelInfo | null;
    modelProvider?: ProviderInstance | null;
    thinkingUnavailable: boolean;
    toolsUnavailable: boolean;
    permissionMode?: PermissionMode;
    contextView: ContextWindowView;
    compacting: boolean;
    acceptAttribute: string;
    /** Whether a picture can be made: an image model is set up, here or at a provider. */
    imageReady?: boolean;
    tightToolbar: boolean;
    speechSupported: boolean;
    /** "home" sits centered on an empty session; "dock" is pinned under the transcript. */
    variant?: "home" | "dock";
    t: (key: string) => string;
    /** `typedText` is the line as typed when a custom command expanded it. */
    onSendMessage: (content: string, attachments?: Attachment[], typedText?: string) => void;
    onStopGeneration: () => void;
    onSelectModel: (name: string) => void;
    onPickPersona?: (personaId: string) => void;
    /** Counts up each time something outside, such as a failed reply, asks for the model menu. */
    modelMenuAsks?: number;
    onCompare?: () => void;
    onOpenSettings: OpenSettings;
    onPatchSettings: (patch: Partial<AppSettings>) => void;
    /** This chat runs without the prompt's safety limits. */
    noLimits?: boolean;
    onNoLimits?: (on: boolean) => void;
    /** The id of the sampling preset this chat uses. */
    preset?: string;
    onPreset?: (id: string | undefined) => void;
    onPermissionMode?: (mode: PermissionMode) => void;
    onCompact?: () => Promise<CompactOutcome>;
    onOpenUsage?: () => void;
    onProjectMemory?: () => void;
    /** With the message box, the removal of a pasted card can be undone from there. */
    removeFile: (index: number, field?: HTMLTextAreaElement | null) => void;
    handleMicClick: () => void;
    /** Returns where the caret goes when the command was written into the text. */
    runSlashCommand: (id: string) => number | void;
    setSlashIndex: React.Dispatch<React.SetStateAction<number>>;
    setCaret: (position: number) => void;
    /** Stretches of the text that run a command, drawn as chips behind the field. */
    chipRanges: Array<[number, number]>;
    onPaste: (e: React.ClipboardEvent) => void;
    onDrop: (e: React.DragEvent) => void;
    processFiles: (files: File[]) => Promise<void>;
    /** Opens the native file picker, which hands videos over as paths; absent where the app has no backend. */
    pickFiles?: () => Promise<void>;
    setCompactLimit: (arg: string) => boolean;
    clearAttachments: () => void;
    stopReading: (file: FileBeingRead) => void;
    /** Code mode: the project folder and branch the turn works in. */
    workContext?: WorkContext;
    remote?: ComposerRemote;
}

export interface WorkContext {
    folder: string;
    branch?: string | null;
    /** Brings the project's files into view. */
    onShow: () => void;
    /** Every project, for the switcher on the folder chip. Without it the chip just shows the files. */
    projects?: { id: string; name: string }[];
    activeProjectId?: string;
    onSelectProject?: (id: string) => void;
    onNewProject?: () => void;
    /** Opens the Sandbox page of Settings, from the sandbox's notice. */
    onSandboxSettings?: () => void;
    /** Project files whose name contains the text, as paths relative to the folder. */
    searchFiles?: (name: string) => Promise<string[]>;
    /** The project folder's path, set while there is no folder there. */
    missingFolder?: string;
}

/** Images, stored videos and sounds get a tile; everything else a chip. */
const isTile = (file: Attachment) => file.type.startsWith("image/") || videoRefOf(file) !== null || soundRefOf(file) !== null;

/** Keeps the highlighted option of a menu in view, only when the highlight moves. A ref callback
 * ran on every render and pulled the list back while a reply streamed, so it could not be scrolled. */
function useActiveOptionInView(open: boolean, index: number) {
    const listRef = useRef<HTMLDivElement>(null);
    // The list opens upward, so a short window or a composer high on the page leaves it less than its full height.
    useLayoutEffect(() => {
        const list = listRef.current;
        const anchor = list?.offsetParent;
        if (!list || !anchor) return;
        const top = list.closest("[data-chat-screen]")?.getBoundingClientRect().top ?? 0;
        list.style.maxHeight = `min(20rem, ${Math.round(anchor.getBoundingClientRect().top - top - LIST_GAP)}px)`;
    });
    useEffect(() => {
        const list = listRef.current;
        const item = list?.querySelector<HTMLElement>('[aria-selected="true"]');
        if (!list || !item) return;
        if (item.offsetTop < list.scrollTop) list.scrollTop = item.offsetTop;
        else if (item.offsetTop + item.offsetHeight > list.scrollTop + list.clientHeight) list.scrollTop = item.offsetTop + item.offsetHeight - list.clientHeight;
    }, [open, index]);
    return listRef;
}

/** A quiet link at the foot of the model menu. */
const MENU_LINK =
    "rounded-xs px-2 py-1 text-[0.75rem] text-text-secondary outline-none hover:bg-surface-raised hover:text-text-primary focus-visible:ring-2 focus-visible:ring-focus disabled:opacity-40 disabled:cursor-not-allowed";

export function Composer({
    model,
    chat,
    surface,
    settings,
    unavailable: downloading,
    input,
    setInput,
    attachedFiles,
    reading,
    remarks,
    fileErrors,
    refusedFiles,
    dismissRefused,
    notice,
    micState,
    micAnalyser,
    micDetail,
    slashMatches,
    expandCommands,
    activeSlashIndex,
    modelInfo,
    modelProvider,
    thinkingUnavailable,
    toolsUnavailable,
    permissionMode,
    contextView,
    compacting,
    acceptAttribute,
    imageReady = true,
    tightToolbar,
    speechSupported,
    variant = "dock",
    t,
    onSendMessage,
    onStopGeneration,
    onSelectModel, onPickPersona,
    modelMenuAsks = 0,
    onCompare,
    onOpenSettings,
    onPatchSettings,
    noLimits = false,
    onNoLimits,
    preset,
    onPreset,
    onPermissionMode,
    onCompact,
    onOpenUsage,
    onProjectMemory,
    removeFile,
    handleMicClick,
    runSlashCommand,
    setSlashIndex,
    setCaret,
    chipRanges,
    onPaste,
    onDrop,
    processFiles,
    stopReading,
    pickFiles,
    setCompactLimit,
    clearAttachments,
    workContext,
    remote,
}: ComposerProps) {
    const enterSends = useContext(EnterSendsContext);
    const inputRef = useRef<HTMLTextAreaElement>(null);
    useTypeAnywhere(inputRef);
    const fileInputRef = useRef<HTMLInputElement>(null);
    const [openMenu, setOpenMenu] = useState<OpenMenu>(null);
    const [menuAsksSeen, setMenuAsksSeen] = useState(modelMenuAsks);
    if (modelMenuAsks !== menuAsksSeen) {
        setMenuAsksSeen(modelMenuAsks);
        setOpenMenu("model");
    }
    // Enter opened the model menu: once it closes, the box has the focus again, so the next Enter sends.
    const returnsToBox = useRef(false);
    useEffect(() => {
        if (openMenu || !returnsToBox.current) return;
        returnsToBox.current = false;
        const focused = document.activeElement;
        if (!focused || focused === document.body || focused.matches("[data-model-button]")) inputRef.current?.focus();
    }, [openMenu]);
    const [forceRequest, setForceRequest] = useState<ForceRequest | null>(null);
    const askToForce = (capability: ForcedCapability, carryOn: () => void) => setForceRequest({ model, capability, carryOn });
    const showPermission = surface === "code" && Boolean(permissionMode && onPermissionMode);
    const queueCtx = useContext(ComposerQueueContext);
    const queued = queueCtx?.chatId === chat.id ? queueCtx : null;
    const queue = queued?.queue ?? [];
    const [editing, setEditing] = useState<{ id: string; text: string } | null>(null);
    useUnfinished("text", Boolean(editing && queue.some((item) => item.id === editing.id && item.content !== editing.text)));
    const [mention, setMention] = useState<Mention | null>(null);
    const [mentionIndex, setMentionIndex] = useState(0);
    const mentionHits = useMentionHits(mention?.query ?? null, workContext?.searchFiles);
    const mentioning = Boolean(mention) && mentionHits.length > 0 && slashMatches.length === 0;
    const mentionListRef = useActiveOptionInView(mentioning, mentionIndex);
    const slashListRef = useActiveOptionInView(slashMatches.length > 0, activeSlashIndex);
    const mentionListId = useId();
    const slashListId = useId();
    const unseenId = useId();
    /** The list above the field, whose highlighted option a screen reader reads while the field keeps the focus. */
    const openList = mentioning
        ? { id: mentionListId, index: mentionIndex }
        : slashMatches.length > 0
          ? { id: slashListId, index: activeSlashIndex }
          : undefined;

    // The palette fills a command in; the caret goes where its value is typed.
    useEffect(() => {
        const focusEnd = () =>
            requestAnimationFrame(() => {
                const field = inputRef.current;
                if (!field) return;
                field.focus();
                field.setSelectionRange(field.value.length, field.value.length);
            });
        window.addEventListener(FILL_EVENT, focusEnd);
        window.addEventListener(RESTORE_EVENT, focusEnd);
        return () => {
            window.removeEventListener(FILL_EVENT, focusEnd);
            window.removeEventListener(RESTORE_EVENT, focusEnd);
        };
    }, []);

    // Re-read on every edit and caret move, since the @word is whatever the caret ends.
    const trackMention = (field: HTMLTextAreaElement) => {
        if (!workContext?.searchFiles) return;
        const next = field.selectionStart === field.selectionEnd ? mentionAt(field.value, field.selectionStart) : null;
        setMention((current) => (current?.start === next?.start && current?.query === next?.query ? current : next));
        if (next?.query !== mention?.query) setMentionIndex(0);
    };

    const chipLayerRef = useRef<HTMLDivElement>(null);

    usePendingPersonas();
    const personaId = personaIdOf(chat.id, chat);
    const webOffByPersona = settings.personas?.find((one) => one.id === personaId)?.toolsOff.includes("web") ?? false;
    const toggleWeb = () => {
        if (webOffByPersona) return;
        if (toolsUnavailable) askToForce("tools", () => onPatchSettings({ webMode: "on" }));
        else onPatchSettings({ webMode: webMode === "on" ? "off" : "on" });
    };
    const chooseFiles = () => {
        // So that Enter sends once the dialog closes.
        inputRef.current?.focus();
        if (pickFiles) void pickFiles();
        else fileInputRef.current?.click();
    };

    /** The commands that work a control of this box; the session runs the others. */
    const controlCommands: Partial<Record<string, () => void>> = {
        model: () => setOpenMenu("model"),
        web: toggleWeb,
        think: () => stepEffort(),
        files: chooseFiles,
        permissions: () => setOpenMenu("permission"),
    };

    const pickSlash = (id: string) => {
        const caret = runSlashCommand(id);
        controlCommands[id]?.();
        if (typeof caret !== "number") return;
        requestAnimationFrame(() => {
            inputRef.current?.focus();
            inputRef.current?.setSelectionRange(caret, caret);
        });
    };

    const pickMention = (path: string) => {
        const field = inputRef.current;
        if (!field || !mention) return;
        const next = insertMention(input, mention, field.selectionStart, path);
        setInput(next.text);
        setMention(null);
        requestAnimationFrame(() => {
            field.focus();
            field.setSelectionRange(next.caret, next.caret);
        });
    };

    useLayoutEffect(() => {
        if (inputRef.current) fitHeight(inputRef.current);
    }, [input, variant]);

    // The wrap changes with the width too, as when the field first lays out or the window is resized.
    useEffect(() => {
        const field = inputRef.current;
        if (!field || typeof ResizeObserver === "undefined") return;
        let width = field.clientWidth;
        const observer = new ResizeObserver(() => {
            if (field.clientWidth === width) return;
            width = field.clientWidth;
            fitHeight(field);
        });
        observer.observe(field);
        return () => observer.disconnect();
    }, []);

    const modelName = modelLabel(model) || t("noModelSelected");
    const { row: nameRow, hasRoom: hasRoomForName } = useRoomForName("[data-model-button]", modelName, tightToolbar);

    const askForThinking = (effort: AppSettings["effort"]) => askToForce("thinking", () => onPatchSettings({ effort }));
    /** How often the level that is already on was picked again. */
    const [effortAgain, setEffortAgain] = useState(0);
    // The selector and the scene in the box take turns: one waits while the other moves.
    const [effortMenu, setEffortMenu] = useState(false);
    const [effortScene, setEffortScene] = useState(false);
    // Ctrl+Shift+E and /think step to the next level; the animal in the box grows or shrinks with it.
    const stepEffort = () => {
        const next = nextEffort(settings.effort, { mode: surface, allowMaxInChat: settings.allowMaxInChat });
        // The control shows Off here, so a yes brings back the saved level instead of stepping past it.
        if (thinkingUnavailable) askForThinking(settings.effort === "off" ? next : settings.effort);
        else onPatchSettings({ effort: next });
    };
    const cycleEffort = useEffectEvent(stepEffort);

    // Claude Code's menu keys: Ctrl+Shift+M mode, Ctrl+Shift+E effort, Ctrl+Shift+I model.
    useEffect(() => {
        const onKey = (event: KeyboardEvent) => {
            if (!modHeld(event) || !event.shiftKey || event.altKey) return;
            // An open dialog, such as the YOLO confirmation, is answered first.
            if (document.querySelector('[aria-modal="true"]')) return;
            const key = letterKey(event);
            if (key === "e") {
                event.preventDefault();
                cycleEffort();
                return;
            }
            const target: OpenMenu = key === "m" && showPermission ? "permission" : key === "i" ? "model" : null;
            if (!target) return;
            event.preventDefault();
            setOpenMenu((current) => (current === target ? null : target));
        };
        window.addEventListener("keydown", onKey);
        return () => window.removeEventListener("keydown", onKey);
    }, [showPermission, settings.effort, settings.allowMaxInChat, surface]);

    const menuState = (name: Exclude<OpenMenu, null>) => ({
        open: openMenu === name,
        onOpenChange: (next: boolean) => setOpenMenu(next ? name : null),
    });

    const handleFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
        const files = e.target.files;
        if (!files) return;
        await processFiles(Array.from(files));
        if (fileInputRef.current) fileInputRef.current.value = "";
    };

    // With no model loaded there is nothing to send to, so the composer says why and where to get one.
    // A provider with models means one only needs picking, so the load banner would mislead.
    const providerGroups = useProviderGroups();
    const cloudModels = (remote?.models.groups ?? providerGroups).length > 0;
    const noModel = !model && !downloading;
    const slowModel = useSlowModel(model);
    const unavailable = downloading ?? (noModel ? t(cloudModels ? "composerPickModel" : "composerNoModel") : undefined);

    const hasMessages = chat.messages.length > 0 || Boolean(chat.unloaded);
    const placeholder = workContext?.searchFiles
        ? remote ? "remoteAskMention" : "composerPlaceholderCode"
        : hasMessages ? "composerReply" : remote ? "remoteAskAnything" : "composerPlaceholder";

    // Said while /image is typed; the text stays in the box until a model can draw it.
    const needsImageModel = !imageReady && /^\/image(\s|$)/i.test(input.trimStart());

    // Held back until a model that sees is chosen, or the photo is removed.
    const photosUnseen = !remote && modelInfo !== null && !canSee(modelInfo.capabilities) && attachedFiles.some((file) => file.type.startsWith("image/"));

    /** What a typed line is sent as, idle or during a reply: a custom command's prompt with the line as typed, or the line itself. */
    const expandTyped = (line: string): { content: string; typedText?: string } => {
        const command = parseSlashArgument(line);
        // /image asks the chat model for a picture; the model writes the prompt and calls the image tool.
        if (command?.id === "image") return { content: `Generate an image: ${command.argument}` };
        const content = expandCommands?.(line) ?? line;
        return content === line ? { content } : { content, typedText: line };
    };

    /** Runs a line that is a command of the app, idle or during a reply. False leaves it to be sent. */
    const ranCommand = (line: string): boolean => {
        const command = parseSlashArgument(line);
        if (command?.id === "compact-limit" && !remote) {
            if (setCompactLimit(command.argument)) setInput("");
            return true;
        }
        const named = bareCommand(line, surface);
        // The session on the computer runs the other commands, and the page has no way to ask for them.
        const bare = remote && named && !controlCommands[named] ? null : named;
        if (bare) pickSlash(bare);
        return bare !== null;
    };
    const viewer = useContext(MediaViewerContext);
    /** What the viewer steps through from here: the files of this message, and not those of the chat above. */
    const waitingMedia = () => attachedFiles.map(attachmentItem).filter((item) => item !== null);

    // A message sent now would go without these files, or without the words of its recording.
    const writingWords = useWritingWords(attachedFiles);
    const wordsToDecide = useWordsToDecide(attachedFiles);
    const isReading = reading.length > 0;
    const isUnready = isReading || writingWords;
    const fileCount = attachedFiles.length + reading.length;

    // Enter meanwhile: the message goes by itself once all of it is there, exactly as it stood.
    // Typing on, adding or removing a file, another chat or a decision to take ends that, so nothing leaves that was not seen.
    const [held, setHeld] = useState<{
        chatId: string;
        text: string;
        remarks: number;
        wordsToDecide: number;
        fileCount: number;
        reading: FileBeingRead[];
        mode: SendMode;
    } | null>(null);
    const holding =
        held !== null &&
        held.chatId === chat.id &&
        held.text === input &&
        held.remarks === remarks &&
        wordsToDecide <= held.wordsToDecide &&
        fileCount === held.fileCount &&
        reading.every((file) => held.reading.includes(file));
    if (held && !holding) setHeld(null);
    const heldBack = (mode: SendMode = "steer"): boolean => {
        if (!isUnready) return false;
        setHeld({ chatId: chat.id, text: input, remarks, wordsToDecide, fileCount, reading, mode });
        return true;
    };
    const waitsToGo = holding && isUnready;
    const goesOnce = t(isReading ? "sendsOnceRead" : "sendsOnceWritten");

    // Without a queue to hand the text to, typing during a reply keeps its old meaning: stop.
    const sendWhileGenerating = (mode: SendMode) => {
        if (needsImageModel || photosUnseen) return;
        const line = withoutControlChars(input).trim();
        if (ranCommand(line)) return;
        if (!queued) {
            onStopGeneration();
            return;
        }
        if (heldBack(mode)) return;
        const { content, typedText } = expandTyped(line);
        if (!content && attachedFiles.length === 0) return;
        // A steer note is text alone, so files and a command, which may run as an agent, fall back to the queue.
        if (mode === "now") queued.sendNow(content, attachedFiles, typedText);
        else if (mode === "queue" || typedText || attachedFiles.length > 0) queued.enqueue(content, attachedFiles, typedText);
        else queued.steer(content);
        setInput("");
        clearAttachments();
        inputRef.current?.focus();
    };

    /** Back to the box, where Enter sends the message without the file. */
    const stopAndReturn = (file: FileBeingRead) => {
        stopReading(file);
        inputRef.current?.focus();
    };

    const removePasted = (file: Attachment) => {
        removeFile(attachedFiles.indexOf(file), inputRef.current);
        inputRef.current?.focus();
    };

    /** Writes a card's text where the caret is. A selection made since stays: the text goes after it. */
    const putBackPasted = (file: Attachment) => {
        removePasted(file);
        const field = inputRef.current;
        if (!field) return;
        field.setSelectionRange(field.selectionEnd, field.selectionEnd);
        replaceSelection(field, file.content);
    };

    const saveEdit = () => {
        if (!editing) return;
        const line = editing.text.trim();
        const item = queue.find((one) => one.id === editing.id);
        if (line && item && line !== typedLine(item)) {
            const { content, typedText } = expandTyped(line);
            queued?.editQueued?.(editing.id, content, typedText);
        }
        setEditing(null);
        inputRef.current?.focus();
    };

    const handleSubmit = (e?: React.FormEvent) => {
        e?.preventDefault();
        if (needsImageModel || photosUnseen) return;
        if (chat.isGenerating) {
            sendWhileGenerating("steer");
            return;
        }
        const line = withoutControlChars(input).trim();
        // Before the model check: with none loaded, /model is how to pick one.
        if (ranCommand(line)) return;
        if (noModel && !remote && (line || fileCount > 0)) {
            returnsToBox.current = true;
            setOpenMenu("model");
            return;
        }
        if (unavailable || heldBack()) return;
        if (!line && attachedFiles.length === 0) return;

        const { content, typedText } = expandTyped(line);
        onSendMessage(content, attachedFiles, typedText);
        setInput("");
        // Sent with this message; left in place they would ride along on the next one.
        clearAttachments();
        inputRef.current?.focus();
    };

    const sendClicked = useRef(false);
    const sendHeld = useEffectEvent((mode: SendMode) => {
        if (chat.isGenerating) sendWhileGenerating(mode);
        // With the model gone meanwhile it stays in the box, and only a pressed Enter opens the menu.
        else if (!noModel) handleSubmit();
    });
    const goesNow = holding && !isUnready ? held.mode : null;
    useEffect(() => {
        // eslint-disable-next-line react-hooks/set-state-in-effect -- sending empties the draft, as pressing Enter does
        if (goesNow) sendHeld(goesNow);
    }, [goesNow]);

    const webMode = toolsUnavailable || webOffByPersona ? "off" : settings.webMode;
    const showContext = !remote && (surface === "code" || contextView.percent > CHAT_CONTEXT_SHOWN_AT);
    const micBusy = micState === "starting" || micState === "loading" || micState === "transcribing";
    const micLabel =
        micState === "recording"
            ? t("listening")
            : micState === "starting"
              ? t("micStarting")
              : micState === "loading"
                ? `${t("loadingSpeechModel")} ${micDetail}`
                : micState === "transcribing"
                  ? t("transcribing")
                  : t("voiceInput");
    const presets = settings.samplingPresets ?? [];
    const activePreset = presets.find((entry) => entry.id === preset);
    // Whether the plus menu goes on after the presets, so their closing line has something to divide.
    const moreAfterPresets = Boolean(modelInfo?.forced?.length) || (tightToolbar && (showContext || speechSupported));
    const plusItems: MenuEntry[] = [
        {
            id: "attach",
            label: t(remote ? "remoteAddPhoto" : "addFiles"),
            icon: <Icon name={remote ? "image" : "file-arrow-up"} size={16} />,
            onSelect: chooseFiles,
        },
        ...(remote
            ? []
            : [
                  {
                      id: "folder",
                      label: t("addFolder"),
                      icon: <Icon name="folder-simple-plus" size={16} />,
                      onSelect: () => onOpenSettings("library"),
                  } satisfies MenuEntry,
              ]),
        ...(remote || surface === "code"
            ? []
            : [
                  {
                      id: "chat-folder",
                      label: t("openChatFolder"),
                      icon: <Icon name="folder-open" size={16} />,
                      onSelect: () => void window.draggy?.chats?.folder(chat.id, true),
                  } satisfies MenuEntry,
              ]),
        {
            id: "extensions",
            label: t("extensions"),
            icon: <Icon name="puzzle-piece" size={16} />,
            onSelect: () => onOpenSettings("extensions"),
        },
        ...(onNoLimits
            ? [
                  {
                      id: "no-limits",
                      label: t("noLimits"),
                      icon: <Icon name="shield-warning" size={16} />,
                      checked: noLimits,
                      toggle: true,
                      onSelect: () => onNoLimits(!noLimits),
                  } satisfies MenuEntry,
              ]
            : []),
        ...(onPreset && presets.length
            ? [
                  { type: "heading", id: "preset-heading", label: t("samplingPresets") } satisfies MenuEntry,
                  ...[{ id: undefined, name: t("samplingPresetDefault") }, ...presets].map(
                      (entry) =>
                          ({
                              id: `preset-${entry.id ?? "default"}`,
                              label: entry.name,
                              checked: entry.id === activePreset?.id,
                              onSelect: () => onPreset(entry.id),
                          }) satisfies MenuEntry,
                  ),
                  { id: "preset-manage", label: t("samplingPresetManage"), onSelect: () => onOpenSettings("models") } satisfies MenuEntry,
                  ...(moreAfterPresets ? [{ type: "separator", id: "preset-end" } satisfies MenuEntry] : []),
              ]
            : []),
        ...(modelInfo?.forced ?? []).map(
            (capability) =>
                ({
                    id: `forced-${capability}`,
                    label: t(capability === "tools" ? "toolsForcedOn" : "thinkingForcedOn"),
                    icon: <Icon name="warning" size={16} />,
                    checked: true,
                    toggle: true,
                    onSelect: () => (remote ? remote.force(model, capability, false) : void forceCapability(model, capability, false)),
                }) satisfies MenuEntry,
        ),
        ...(tightToolbar && showContext
            ? [
                  {
                      id: "context",
                      label: `${t("contextWindow")} · ${Math.round(contextView.percent)}%`,
                      icon: <Icon name="circle-half" size={16} />,
                      disabled: !onOpenUsage,
                      onSelect: () => onOpenUsage?.(),
                  } satisfies MenuEntry,
              ]
            : []),
        ...(tightToolbar && speechSupported
            ? [
                  {
                      id: "mic",
                      label: micLabel,
                      icon: <Icon name={micState === "recording" ? "microphone-slash" : "microphone"} size={16} />,
                      disabled: micBusy,
                      onSelect: handleMicClick,
                  } satisfies MenuEntry,
              ]
            : []),
    ];

    // What a turn actually sends can be lower than the level picked (Chat caps Max): say so on the pill.
    const sentLevel = effectiveEffort({
        asked: settings.effort,
        mode: surface,
        allowMaxInChat: settings.allowMaxInChat,
        canThink: thinkingUnavailable ? false : null,
        supported: supportedEfforts(modelInfo?.efforts),
        slowBlocksThinking: false,
    }).sent;
    const toolsStopThinking = modelInfo?.toolsStopThinking === true && !toolsUnavailable;

    const effortProps = {
        value: settings.effort,
        sent: toolsStopThinking ? ("off" as const) : sentLevel,
        mode: surface,
        allowMaxInChat: settings.allowMaxInChat,
        endpointDefault: modelInfo?.defaultEffort,
        toolsStopThinking,
        toolsStopAuto: modelInfo ? modelInfo.toolsStopAuto === true : undefined,
        unavailable: thinkingUnavailable ? `${displayModelName(model)} ${t("thinkingNotSupported")}` : undefined,
        onEnableThinking: askForThinking,
        onChange: (effort: AppSettings["effort"]) => onPatchSettings({ effort }),
        onAllowMax: remote ? undefined : () => onOpenSettings("chat", { setting: "allowMaxInChat" }),
        t,
    };

    const modelGlyph = modelLogo(model) || modelProvider ? (
        <ProviderIcon type={modelLogo(model) ?? modelProvider?.type} name={modelProvider?.label ?? model} size="w-4 h-4" />
    ) : isRemote(model) ? (
        <Icon name="cloud" size={16} />
    ) : (
        <Logo className="w-4 h-4" />
    );

    const hasDraft = input.trim() !== "" || fileCount > 0;
    const canSend = hasDraft && !unavailable && !photosUnseen;

    // Files never go along with a note for the running reply, so Enter then waits for its end.
    const waysToSend = !queued?.sendQueuedNow ? t("queueAdd") : [
        ...(fileCount > 0 ? [["Enter", "queueAdd"]] : [["Enter", "queueSendNext"], ["Mod+Enter", "queueAdd"]]),
        ["Mod+Shift+Enter", "queueSendInstead"],
    ]
        .map(([keys, way]) => `${keyLabel(keys)}: ${t(way)}`)
        .join("\n");

    const steers = queued?.pendingSteers ?? [];
    const unsteer = queued?.unsteer;
    const takeBackSteer = (index: number) => {
        const text = steers[index];
        if (text === undefined || !unsteer?.(index)) return;
        restoreToComposer(text);
    };
    const sendSteerNow = (index: number) => {
        const text = steers[index];
        if (text !== undefined && unsteer?.(index)) queued?.sendNow(text);
    };
    // Reasons the tab turns to a warning, besides the sandbox, which the tab reads itself.
    const tabWarnings = [unavailable, toolsUnavailable ? t("needsToolModel") : undefined].filter((reason): reason is string => Boolean(reason));
    const whyNoTools = modelInfo?.toolsRefusedAt
        ? t("toolsRefused").replace("{model}", displayModelName(model))
        : `${displayModelName(model)} ${t("toolsNotNative")}`;
    const webTitle = webOffByPersona
        ? t("personaWebOff")
        : toolsUnavailable ? whyNoTools : `${t("webAccess")}: ${t(webMode === "on" ? "webOn" : "webOff")}`;

    return (
        <div data-region="composer" tabIndex={-1} className={variant === "dock" ? "app-page px-4 pb-4 pt-2 bg-surface-canvas z-10" : "w-full"}>
            <div className={`${variant === "dock" ? "max-w-[var(--chat-column)]" : "max-w-[720px]"} mx-auto relative`}>
                {mentioning && (
                    <div
                        ref={mentionListRef}
                        id={mentionListId}
                        role="listbox"
                        aria-label={t("mentionFiles")}
                        className="absolute bottom-full mb-2 start-0 end-0 z-40 py-1 max-h-80 overflow-y-auto rounded-sm bg-surface-base shadow-elev-1 float-in"
                    >
                        {mentionHits.map((path, index) => {
                            const isFolder = path.endsWith("/");
                            const cut = path.replace(/\/$/, "").lastIndexOf("/") + 1;
                            return (
                                <button
                                    key={path}
                                    id={`${mentionListId}-${index}`}
                                    type="button"
                                    role="option"
                                    aria-selected={index === mentionIndex}
                                    onMouseDown={(event) => {
                                        event.preventDefault();
                                        pickMention(path);
                                    }}
                                    className={`w-full flex items-center gap-2 px-3 py-1.5 text-start text-[0.8125rem] ${
                                        index === mentionIndex ? "bg-surface-raised text-text-primary" : "text-text-secondary hover:bg-surface-raised"
                                    }`}
                                >
                                    <Icon name={isFolder ? "folder-simple" : "file"} size={16} className="flex-shrink-0 text-text-tertiary" />
                                    <span className="font-mono text-[0.75rem] text-text-primary flex-shrink-0">{path.slice(cut)}</span>
                                    {cut > 0 && (
                                        <span dir="ltr" className="min-w-0 truncate font-mono text-[0.75rem] text-text-tertiary">
                                            {path.slice(0, cut - 1)}
                                        </span>
                                    )}
                                </button>
                            );
                        })}
                    </div>
                )}

                {slashMatches.length > 0 && (
                    <div
                        ref={slashListRef}
                        id={slashListId}
                        role="listbox"
                        aria-label={t("slashCommands")}
                        className="absolute bottom-full mb-2 start-0 end-0 z-40 py-1 max-h-80 overflow-y-auto rounded-sm bg-surface-base shadow-elev-1 float-in"
                    >
                        {slashMatches.map((command, index) => (
                            <button
                                key={command.id}
                                id={`${slashListId}-${index}`}
                                type="button"
                                role="option"
                                aria-selected={index === activeSlashIndex}
                                onMouseDown={(event) => {
                                    event.preventDefault();
                                    pickSlash(command.id);
                                }}
                                className={`w-full flex items-baseline gap-3 px-3 py-1.5 text-start text-[0.8125rem] ${
                                    index === activeSlashIndex ? "bg-surface-raised text-text-primary" : "text-text-secondary hover:bg-surface-raised"
                                }`}
                            >
                                <span className="font-mono text-[0.75rem] text-text-primary flex-shrink-0">/{command.id}</span>
                                {command.badge && (
                                    <span className="flex-shrink-0 rounded px-1 text-[0.6875rem] text-text-tertiary border border-rule">{command.badge === "prompt" ? t("slashPromptBadge") : command.badge}</span>
                                )}
                                <span className="min-w-0 truncate">{command.description ?? t(command.label)}</span>
                            </button>
                        ))}
                    </div>
                )}

                {noModel && !cloudModels && (
                    <p role="status" className="mb-2 px-1 text-[0.8125rem] text-text-secondary">
                        {t("composerNoModelHint")}{" "}
                        <button
                            type="button"
                            onClick={() => onOpenSettings("models")}
                            className="text-text-primary underline underline-offset-2 decoration-rule-strong hover:decoration-current"
                        >
                            {t("openModels")}
                        </button>
                    </p>
                )}

                {needsImageModel && (
                    <p role="status" className="mb-2 px-1 text-[0.8125rem] text-text-secondary">
                        {t("imageErrorNoModel")}{" "}
                        <button
                            type="button"
                            onClick={() => onOpenSettings("models")}
                            className="text-text-primary underline underline-offset-2 decoration-rule-strong hover:decoration-current"
                        >
                            {t("openModels")}
                        </button>
                    </p>
                )}

                {workContext?.missingFolder && (
                    <p role="status" className="mb-2 px-1 text-[0.8125rem] wrap-anywhere text-warn">
                        {t("projectFolderMissing").replace("{path}", () => workContext.missingFolder!)}
                    </p>
                )}

                {slowModel && surface === "code" && (
                    <p role="status" className="mb-2 px-1 text-[0.8125rem] text-text-secondary">
                        {t("slowCodeNotice")}
                    </p>
                )}

                {workContext && (
                    <div className="relative z-[1] flex min-w-0 ps-6 pe-12">
                        <WorkTab work={workContext} percent={remote ? undefined : contextView.percent} warnings={tabWarnings} yolo={permissionMode === "auto"} t={t} />
                    </div>
                )}

                <form
                    onSubmit={handleSubmit}
                    // Send goes once pressed during a reply, and what stood beside it moves there, so the second click of a double-click lands on that.
                    onClickCapture={(e) => {
                        if (e.detail < 2) sendClicked.current = (e.target as Element).closest("[type=submit]") !== null;
                        else if (sendClicked.current) {
                            e.preventDefault();
                            e.stopPropagation();
                        }
                    }}
                    className="relative rounded-lg bg-surface-base border border-rule shadow-elev-1 focus-within:border-rule-strong transition-colors duration-120"
                >
                    <EffortBackdropPixel level={settings.effort} known={autoLevel(effortProps)} again={effortAgain} quiet={thinkingUnavailable} hold={effortMenu} onPlay={setEffortScene} />
                    <div className="relative flex flex-col">
                        <div className="overflow-hidden rounded-t-lg flex-shrink-0">
                            <RemoteFilesNotice
                                model={model}
                                provider={modelProvider?.label}
                                inProject={surface === "code" && Boolean(onProjectMemory)}
                                t={t}
                            />
                            {/* Keyed, so leaving a chat that is still writing is not taken for a finished answer. */}
                            {!remote && <StarNotice key={chat.id} generating={chat.isGenerating} messages={chat.messages} t={t} />}
                        </div>

                        {queued && (queue.length > 0 || steers.length > 0) && (
                            <QueueCard
                                queue={queue}
                                editing={editing}
                                setEditing={setEditing}
                                saveEdit={queued.editQueued && saveEdit}
                                onMove={queued.moveQueued}
                                onSendNow={queued.sendQueuedNow}
                                onRemove={queued.removeQueued}
                                onClear={() => {
                                    const notes: string[] = [];
                                    // From the last, so the others keep their place. A note the turn has read by now stays sent.
                                    for (let i = steers.length - 1; i >= 0; i -= 1) if (unsteer?.(i)) notes.unshift(steers[i]);
                                    queue.forEach((item) => queued.removeQueued(item.id));
                                    if (queue.length + notes.length > 0) queued.onCleared?.(queue, notes);
                                }}
                                steers={steers}
                                onUnsteer={unsteer && takeBackSteer}
                                onSendSteerNow={unsteer && sendSteerNow}
                                onRemoveSteer={unsteer}
                                t={t}
                            />
                        )}

                        {(notice || fileErrors.length > 0 || refusedFiles.length > 0 || attachedFiles.length > 0 || isReading) && (
                            <div className="px-3 pt-2.5 pb-1 flex flex-col gap-1.5">
                                {/* Image, video and sound tiles */}
                                {(attachedFiles.some(isTile) || reading.some((file) => file.isMedia)) && (
                                    <ChatMediaContext value={waitingMedia}>
                                        <div className="flex flex-wrap gap-2">
                                            {attachedFiles.filter(isTile).map((file, idx) => {
                                                const video = videoRefOf(file);
                                                const onDelete = () => removeFile(attachedFiles.indexOf(file));
                                                const sound = soundRefOf(file);
                                                if (sound) return <SoundTile key={`tile-${idx}`} sound={sound} t={t} onDelete={onDelete} />;
                                                if (video) return <VideoTile key={`tile-${idx}`} video={video} t={t} onDelete={onDelete} />;
                                                const item = attachmentItem(file);
                                                return (
                                                    <ImagePreview
                                                        key={`tile-${idx}`}
                                                        src={file.content}
                                                        alt={file.name}
                                                        onDelete={onDelete}
                                                        onOpen={item ? (event) => viewer.open(item, event.currentTarget, waitingMedia()) : undefined}
                                                    />
                                                );
                                            })}
                                            {reading.filter((file) => file.isMedia).map((file, idx) => (
                                                <ReadingTile key={`reading-${idx}`} name={file.name} onDelete={() => stopAndReturn(file)} />
                                            ))}
                                        </div>
                                    </ChatMediaContext>
                                )}
                                {photosUnseen && (
                                    <UnseenPhotos
                                        id={unseenId}
                                        model={model}
                                        favorites={settings.favoriteModels}
                                        onSwitch={(name) => {
                                            onSelectModel(name);
                                            // The button goes with the sentence, so the focus moves on to the question.
                                            inputRef.current?.focus();
                                        }}
                                        onChoose={() => setOpenMenu("seeing-model")}
                                        t={t}
                                    />
                                )}
                                {/* Non-image file chips */}
                                {(notice || fileErrors.length > 0 || refusedFiles.length > 0 || reading.some((file) => !file.isMedia) || attachedFiles.some((f) => !isTile(f))) && (
                                    <div className="flex flex-wrap gap-1.5">
                                        {notice && (
                                            <span role="status" className="inline-flex items-center gap-1.5 h-6 px-2 rounded-pill bg-surface-tint text-[0.75rem] text-text-secondary">
                                                <Icon name="check" size={16} />
                                                {notice}
                                            </span>
                                        )}
                                        {refusedFiles.map((message) => (
                                            <span
                                                key={message}
                                                role="alert"
                                                className="inline-flex items-center gap-1.5 min-h-6 ps-2 pe-1 py-0.5 rounded-lg bg-danger/10 text-[0.75rem] text-danger wrap-anywhere"
                                            >
                                                <Icon name="warning-circle" size={16} />
                                                {message}
                                                <button
                                                    type="button"
                                                    aria-label={`${t("dismiss")}: ${message}`}
                                                    title={t("dismiss")}
                                                    onClick={() => {
                                                        dismissRefused(message);
                                                        inputRef.current?.focus();
                                                    }}
                                                    className="relative before:absolute before:-inset-[3px] shrink-0 p-0.5 rounded-xs hover:bg-danger/10"
                                                >
                                                    <Icon name="x" size={14} />
                                                </button>
                                            </span>
                                        ))}
                                        {fileErrors.map((message) => (
                                            <span
                                                key={message}
                                                role="alert"
                                                className="inline-flex items-center gap-1.5 min-h-6 px-2 py-0.5 rounded-lg bg-danger/10 text-[0.75rem] text-danger wrap-anywhere"
                                            >
                                                <Icon name="warning-circle" size={16} />
                                                {message}
                                            </span>
                                        ))}
                                        {attachedFiles
                                            .filter((file) => !isTile(file))
                                            .map((file, idx) => isPasted(file) ? (
                                                <PastedCard key={`non-img-${idx}`} file={file} t={t} onPutBack={() => putBackPasted(file)} onRemove={() => removePasted(file)} messageBox={inputRef} />
                                            ) : (
                                                <Chip
                                                    key={`non-img-${idx}`}
                                                    size="dense"
                                                    tabIndex={-1}
                                                    className="max-w-[200px] cursor-default"
                                                    icon={<Icon name="file-text" size={16} />}
                                                    label={file.name}
                                                    onDelete={() => removeFile(attachedFiles.indexOf(file))}
                                                />
                                            ))}
                                        {reading.filter((file) => !file.isMedia).map((file, idx) => (
                                            <Chip
                                                key={`reading-${idx}`}
                                                size="dense"
                                                tabIndex={-1}
                                                aria-busy
                                                title={t("fileReading").replace("{name}", file.name)}
                                                className="max-w-[200px] cursor-default"
                                                icon={<Icon name="circle-notch" size={16} className="animate-spin" />}
                                                label={file.name}
                                                onDelete={() => stopAndReturn(file)}
                                            />
                                        ))}
                                    </div>
                                )}
                            </div>
                        )}

                        <div className="relative">
                            {chipRanges.length > 0 && (
                                <div
                                    ref={chipLayerRef}
                                    aria-hidden="true"
                                    data-testid="command-chips"
                                    className="absolute inset-0 px-4 pt-3.5 pb-1 text-[0.9375rem] leading-6 whitespace-pre-wrap break-words overflow-y-auto pointer-events-none text-transparent"
                                    style={{ scrollbarColor: "transparent transparent" }}
                                >
                                    {chipSegments(input, chipRanges).map((part, index) =>
                                        part.chip ? (
                                            <mark key={index} className="rounded-xs bg-[var(--accent-soft)] text-[var(--accent-ink)]">
                                                {part.text}
                                            </mark>
                                        ) : (
                                            <span key={index}>{part.text}</span>
                                        ),
                                    )}
                                    {/* A last newline needs a line of its own, as it has in the field. */}
                                    {input.endsWith("\n") ? "​" : null}
                                </div>
                            )}
                            <textarea
                                ref={inputRef}
                                data-chat-box
                                value={input}
                                aria-label={t("messageModel")}
                                enterKeyHint={enterSends ? "send" : "enter"}
                                aria-describedby={photosUnseen ? unseenId : undefined}
                                aria-controls={openList?.id}
                                aria-activedescendant={openList && `${openList.id}-${openList.index}`}
                                onChange={(e) => {
                                    setInput(e.target.value);
                                    setCaret(e.target.selectionStart);
                                    trackMention(e.target);
                                }}
                                onSelect={(e) => {
                                    setCaret(e.currentTarget.selectionStart);
                                    trackMention(e.currentTarget);
                                }}
                                onScroll={(e) => {
                                    if (chipLayerRef.current) chipLayerRef.current.scrollTop = e.currentTarget.scrollTop;
                                }}
                                onBlur={() => setMention(null)}
                                onPaste={onPaste}
                                onDrop={onDrop}
                                onKeyDown={(e) => {
                                    if (composing(e)) return;
                                    if (mentioning) {
                                        if (e.key === "ArrowDown" || e.key === "ArrowUp") {
                                            e.preventDefault();
                                            const step = e.key === "ArrowDown" ? 1 : -1;
                                            setMentionIndex((i) => (i + step + mentionHits.length) % mentionHits.length);
                                            return;
                                        }
                                        if (isTab(e) || (e.key === "Enter" && !e.shiftKey)) {
                                            e.preventDefault();
                                            pickMention(mentionHits[Math.min(mentionIndex, mentionHits.length - 1)]);
                                            return;
                                        }
                                        if (e.key === "Escape") {
                                            e.preventDefault();
                                            setMention(null);
                                            return;
                                        }
                                    }
                                    if (slashMatches.length > 0) {
                                        if (e.key === "ArrowDown") {
                                            e.preventDefault();
                                            setSlashIndex((i) => (i + 1) % slashMatches.length);
                                            return;
                                        }
                                        if (e.key === "ArrowUp") {
                                            e.preventDefault();
                                            setSlashIndex((i) => (i - 1 + slashMatches.length) % slashMatches.length);
                                            return;
                                        }
                                        if (isTab(e) || (e.key === "Enter" && !e.shiftKey)) {
                                            e.preventDefault();
                                            pickSlash(slashMatches[activeSlashIndex].id);
                                            return;
                                        }
                                        if (e.key === "Escape") {
                                            e.preventDefault();
                                            if (input.startsWith("/") && !/\s/.test(input)) setInput("");
                                            return;
                                        }
                                    }
                                    if (e.key === "ArrowUp" && !e.altKey && !input && queue.length > 0 && queued?.editQueued) {
                                        e.preventDefault();
                                        const last = queue[queue.length - 1];
                                        setEditing({ id: last.id, text: typedLine(last) });
                                        return;
                                    }
                                    if (e.key === "Enter" && modHeld(e)) {
                                        e.preventDefault();
                                        if (chat.isGenerating) sendWhileGenerating(e.shiftKey ? "now" : "queue");
                                        else handleSubmit();
                                        return;
                                    }
                                    // On macOS Ctrl stays with the system, so Ctrl+Enter is not a send there.
                                    if (e.key === "Enter" && enterSends && !e.shiftKey && !e.ctrlKey) {
                                        e.preventDefault();
                                        if (chat.isGenerating) sendWhileGenerating("steer");
                                        else handleSubmit();
                                    }
                                }}
                                placeholder={unavailable ?? t(placeholder)}
                                className="block w-full bg-transparent px-4 pt-3.5 pb-1 text-[0.9375rem] leading-6 text-text-primary placeholder:text-text-secondary resize-none overflow-x-hidden overflow-y-auto focus:outline-none"
                                rows={1}
                                style={{ minHeight: "42px", maxHeight: `min(${MAX_INPUT_HEIGHT}px, 25vh)` }}
                            />
                        </div>

                        {/* A narrow window folds No limits, the context wheel and the mic into the add menu. */}
                        <div ref={nameRow} data-testid="composer-row" className="flex items-center justify-end gap-1 px-2 pb-2 min-w-0">
                            {/* What shapes a turn. It never clips, as the animal is higher than the row. */}
                            <div data-testid="composer-tools" className="me-auto flex shrink-0 items-center gap-1">
                                <input type="file" multiple accept={acceptAttribute} ref={fileInputRef} className="hidden" onChange={handleFileChange} />
                                <Menu
                                    label={t("composerAdd")}
                                    side="top"
                                    align="start"
                                    items={plusItems}
                                    trigger={(props) => (
                                        <button {...props} type="button" aria-label={t("composerAdd")} title={t("composerAdd")} className={TOOL_BUTTON}>
                                            <Icon name="plus" size={20} />
                                        </button>
                                    )}
                                />
                                <WebSwitch
                                    on={webMode === "on"}
                                    unavailable={toolsUnavailable}
                                    label={t("webAccess")}
                                    title={webTitle}
                                    onToggle={toggleWeb}
                                />
                                {showPermission && (
                                    <PermissionPicker
                                        mode={permissionMode!}
                                        {...menuState("permission")}
                                        onPick={onPermissionMode!}
                                        toolsUnavailable={toolsUnavailable}
                                        onEnableTools={(carryOn) => askToForce("tools", carryOn)}
                                        commandsOutside={remote?.commandsOutside}
                                        smartThere={remote?.smart}
                                        t={t}
                                    />
                                )}
                                <EffortPixelControl tight={tightToolbar} busy={chat.isGenerating} calm={effortScene} onMenu={setEffortMenu} onAgain={() => setEffortAgain((times) => times + 1)} {...effortProps} />
                            </div>
                            {onPickPersona && Boolean(settings.personas?.length) && (
                                <PersonaPicker personas={settings.personas!} activeId={personaId} onPick={onPickPersona} t={t} />
                            )}
                            <Popover
                                label={t(openMenu === "seeing-model" ? "chooseSeeingModel" : "model")}
                                side="top"
                                align="end"
                                className="w-[22rem] p-2 flex flex-col gap-2"
                                anchorClassName="inline-flex min-w-0"
                                {...menuState("model")}
                                open={openMenu === "model" || openMenu === "seeing-model"}
                                trigger={(props) => (
                                    <Chip
                                        {...props}
                                        // Folded, the name needs the caret's room.
                                        dropdown={!tightToolbar}
                                        icon={modelGlyph}
                                        data-model-button
                                        // The name stays the button's name for a screen reader.
                                        className={`relative max-w-[220px] min-w-0 shrink ${hasRoomForName ? "" : "w-7 !px-0 justify-center [&>.truncate]:sr-only"}`}
                                        label={modelName}
                                        title={`${modelProvider ? `${modelProvider.label} · ` : ""}${displayModelName(model)} (${keyLabel("Mod+Shift+I")})`}
                                    />
                                )}
                            >
                                {(close) => (
                                    <>
                                        <ModelChoices
                                            open
                                            seeing={openMenu === "seeing-model"}
                                            model={model}
                                            onPick={(name) => {
                                                onSelectModel(name);
                                                close();
                                            }}
                                            favorites={settings.favoriteModels}
                                            onToggleFavorite={
                                                remote
                                                    ? undefined
                                                    : (name) => onPatchSettings({ favoriteModels: toggleFavoriteModel(settings.favoriteModels, name) })
                                            }
                                            given={remote?.models}
                                            t={t}
                                        />
                                        {modelProvider?.type === ROUTED_PROVIDER && <RoutingModes instance={modelProvider} model={model} t={t} />}
                                        <div className="border-t border-rule -mx-2" />
                                        <div className="flex flex-wrap items-center gap-x-1">
                                            {(remote ? (["models"] as const) : (["models", "providers"] as const)).map((tab) => (
                                                <button
                                                    key={tab}
                                                    type="button"
                                                    aria-label={t(tab === "models" ? "manageModels" : "providers")}
                                                    title={t(tab === "models" ? "manageModels" : "providers")}
                                                    onClick={() => {
                                                        close();
                                                        onOpenSettings(tab);
                                                    }}
                                                    className={MENU_LINK}
                                                >
                                                    {t(tab)}
                                                </button>
                                            ))}
                                            {onCompare && (
                                                <button
                                                    type="button"
                                                    disabled={chat.isGenerating}
                                                    title={chat.isGenerating ? t("compareBusy") : undefined}
                                                    onClick={() => {
                                                        close();
                                                        onCompare();
                                                    }}
                                                    className={`ms-auto ${MENU_LINK}`}
                                                >
                                                    {t("compareModels")}
                                                </button>
                                            )}
                                        </div>
                                    </>
                                )}
                            </Popover>

                            {noLimits && onNoLimits && !tightToolbar ? (
                                <Chip
                                    selected
                                    className="shrink-0"
                                    icon={<Icon name="shield-warning" size={16} />}
                                    label={t("noLimits")}
                                    title={isUnrestricted(model) ? t("noLimitsActive") : `${t("noLimitsPromptOnly")} ${t("noLimitsActive")}`}
                                    onClick={() => onNoLimits(false)}
                                />
                            ) : null}

                            {activePreset && onPreset && !tightToolbar ? (
                                <Chip
                                    selected
                                    icon={<Icon name="sliders-horizontal" size={16} />}
                                    label={activePreset.name}
                                    title={t("samplingPresets")}
                                    onClick={() => onPreset(undefined)}
                                />
                            ) : null}

                            {showContext && !tightToolbar && (
                                <ContextWheel
                                    view={contextView}
                                    t={t}
                                    compacting={compacting}
                                    onCompact={onCompact ? () => void onCompact() : undefined}
                                    onOpenUsage={onOpenUsage}
                                />
                            )}

                            {micState === "recording" && micAnalyser && !tightToolbar && <MicWave analyser={micAnalyser} />}

                            {speechSupported && (!tightToolbar || micState === "recording") && (
                                <IconButton
                                    name={micState === "recording" ? "microphone-slash" : micBusy ? "circle-notch" : "microphone"}
                                    label={micLabel}
                                    size="dense"
                                    disabled={micBusy}
                                    onClick={handleMicClick}
                                    className={`shrink-0 ${micBusy ? "[&_svg]:animate-spin" : ""} ${micState === "recording" ? "!text-danger" : ""}`}
                                />
                            )}

                            <span role="status" className="sr-only">{waitsToGo ? goesOnce : ""}</span>
                            {chat.isGenerating && queued && canSend && (
                                <IconButton
                                    type="submit"
                                    name={waitsToGo ? "circle-notch" : "arrow-up"}
                                    label={t("send")}
                                    title={waitsToGo ? goesOnce : waysToSend}
                                    className={`!size-9 shrink-0 ${waitsToGo ? "[&_svg]:animate-spin" : ""}`}
                                />
                            )}
                            {chat.isGenerating ? (
                                // Stop appears where Send was, so the second click of a double-click on Send lands here.
                                <IconButton data-stop="true" name="stop" filled label={t("stopGenerating")} shortcut="Esc" variant="primary" className="!size-9 shrink-0" onClick={(e) => e.detail < 2 && onStopGeneration()} />
                            ) : (
                                <IconButton
                                    type="submit"
                                    name={waitsToGo ? "circle-notch" : "arrow-up"}
                                    label={t("send")}
                                    variant={canSend ? "primary" : "ghost"}
                                    disabled={!canSend}
                                    title={unavailable ?? (photosUnseen ? t("photoNeedsEyes") : isUnready ? goesOnce : t("send"))}
                                    className={`!size-9 shrink-0 ${canSend ? "" : "bg-surface-tint"} ${waitsToGo ? "[&_svg]:animate-spin" : ""}`}
                                />
                            )}
                        </div>
                    </div>
                </form>
            </div>
            {forceRequest && (
                <ConfirmDialog
                    title={t(forceRequest.capability === "tools" ? "forceToolsTitle" : "forceThinkingTitle")}
                    body={t(forceRequest.capability === "tools" ? "forceToolsBody" : "forceThinkingBody")}
                    confirmLabel={t("answerYes")}
                    cancelLabel={t("answerNo")}
                    tone="primary"
                    onCancel={() => setForceRequest(null)}
                    onConfirm={() => {
                        setForceRequest(null);
                        if (remote) return remote.force(forceRequest.model, forceRequest.capability, true, forceRequest.carryOn);
                        void forceCapability(forceRequest.model, forceRequest.capability, true);
                        forceRequest.carryOn();
                    }}
                />
            )}
        </div>
    );
}
