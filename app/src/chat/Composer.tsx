import { useProviderGroups } from "../providers/modelOptions";
import React, { createContext, useContext, useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from "react";
import { SandboxGitNotice, SandboxNotice } from "./SandboxNotice";
import ContextWheel from "./ContextWheel";
import PermissionPicker from "./PermissionPicker";
import ModelChoices from "../providers/ModelChoices";
import { toggleFavoriteModel } from "../providers/favoriteModels";
import RemoteFilesNotice from "../providers/RemoteFilesNotice";
import StarNotice from "./StarNotice";
import { ProviderIcon } from "../providers/ProviderIcon";
import Logo from "../Logo";
import { displayModelName, modelLabel } from "../llama";
import { isRemote } from "../ai/providers";
import { isUnrestricted } from "../noLimits/variants";
import { useSlowModel } from "./useSlowModel";
import { chipSegments, parseSlashArgument } from "./slashCommands";
import { FILL_EVENT, RESTORE_EVENT, insertMention, mentionAt, useMentionHits, type Mention } from "./mentions";
import { isBinary } from "../utils";
import { draftKeyFor } from "./useChatSession";
import { ImagePreview } from "../ui/ImagePreview";
import { Chip, Fuse, Icon, IconButton, Kbd, Menu, Popover, type MenuEntry } from "../ui";
import { QueueCard } from "./QueueCard";
import { VideoTile } from "./VideoAttachment";
import { videoRefOf } from "./videoRef";
import type { ModelInfo } from "../llama";
import type { ContextWindowView } from "../agent/contextBreakdown";
import type { CompactOutcome } from "../agent/taskManager";
import type { SettingsTab } from "../settings/pages";
import { MicWave } from "./MicWave";
import type {
    AppSettings,
    Attachment,
    ChatSession,
    EffortLevel,
    PermissionMode,
    ProviderInstance,
    QueuedMessage,
} from "../types";
import { allowedEfforts, effectiveEffort, effortColor, EFFORT_ORDER, nextEffort } from "../ai/effort";
import { EffortSlider } from "./EffortSlider";
import { EFFORT_LABELS } from "../settings/pages";
import { composing, keyLabel, modHeld } from "../ui/shortcuts";

const MAX_INPUT_HEIGHT = 200;
const WEB_MODE_ORDER: AppSettings["webMode"][] = ["on", "off"];
const WEB_MODE_LABELS: Record<AppSettings["webMode"], string> = {
    on: "webOn",
    off: "webOff",
};

/** Grows the field with its text, up to the cap, and preserves scroll position. */
function fitHeight(field: HTMLTextAreaElement) {
    const prevScroll = field.scrollTop;
    field.style.height = "auto";
    const nextHeight = Math.min(field.scrollHeight, MAX_INPUT_HEIGHT);
    field.style.height = `${nextHeight}px`;
    field.style.overflowY = field.scrollHeight > MAX_INPUT_HEIGHT ? "auto" : "hidden";
    field.scrollTop = prevScroll;
}


type OpenMenu = "permission" | "effort" | "model" | null;

/** Queue of the chat on screen, bound to its id by the app so the composer never acts on another chat. */
export interface ComposerQueue {
    chatId: string;
    queue: QueuedMessage[];
    /** Notes the running turn has not read yet; the transcript shows them as sent. */
    pendingSteers?: string[];
    enqueue: (content: string, attachments?: Attachment[]) => void;
    steer: (content: string) => void;
    /** Takes back an unread note; false once the turn has read it. */
    unsteer?: (index: number) => boolean;
    sendNow: (content: string, attachments?: Attachment[]) => void;
    editQueued: (id: string, content: string) => void;
    removeQueued: (id: string) => void;
    moveQueued: (id: string, offset: number) => void;
    sendQueuedNow: (id: string) => void;
}

// Lives beside Composer so MainColumn can supply the queue without threading props through ChatScreen.
// eslint-disable-next-line react-refresh/only-export-components
export const ComposerQueueContext = createContext<ComposerQueue | null>(null);

export interface ComposerProps {
    model: string;
    chat: ChatSession;
    surface: "chat" | "code";
    settings: AppSettings;
    unavailable?: string;
    input: string;
    setInput: React.Dispatch<React.SetStateAction<string>>;
    attachedFiles: Attachment[];
    fileErrors: string[];
    notice: string | null;
    micState: "idle" | "recording" | "loading" | "transcribing";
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
    tightToolbar: boolean;
    speechSupported: boolean;
    /** "home" sits centered on an empty session; "dock" is pinned under the transcript. */
    variant?: "home" | "dock";
    t: (key: string) => string;
    /** `typedText` is the line as typed when a custom command expanded it. */
    onSendMessage: (content: string, attachments?: Attachment[], typedText?: string) => void;
    onStopGeneration: () => void;
    onSelectModel: (name: string) => void;
    onCompare?: () => void;
    onOpenSettings: (tab: SettingsTab) => void;
    onPatchSettings: (patch: Partial<AppSettings>) => void;
    /** This chat runs without the prompt's safety limits. */
    noLimits?: boolean;
    onNoLimits?: (on: boolean) => void;
    onPermissionMode?: (mode: PermissionMode) => void;
    onCompact?: () => Promise<CompactOutcome>;
    onOpenUsage?: () => void;
    onProjectMemory?: () => void;
    removeFile: (index: number) => void;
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
    /** Code mode: the project folder and branch the turn works in. */
    workContext?: WorkContext;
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
    /** Project files whose name contains the text, as paths relative to the folder. */
    searchFiles?: (name: string) => Promise<string[]>;
}

/** Images and stored videos get a square tile; everything else a chip. */
const isTile = (file: Attachment) => file.type.startsWith("image/") || videoRefOf(file) !== null;

/* Prompt field, attachments, the mode, effort and model chips, and the token budget meter. */
/** Five small bars, filled up to the level; a dot marks a turn sent lower than asked. */
/** Keeps the highlighted option of a menu in view, only when the highlight moves. A ref callback
 * ran on every render and pulled the list back while a reply streamed, so it could not be scrolled. */
function useActiveOptionInView(open: boolean, index: number) {
    const listRef = useRef<HTMLDivElement>(null);
    useEffect(() => {
        const list = listRef.current;
        const item = list?.querySelector<HTMLElement>('[aria-selected="true"]');
        if (!list || !item) return;
        if (item.offsetTop < list.scrollTop) list.scrollTop = item.offsetTop;
        else if (item.offsetTop + item.offsetHeight > list.scrollTop + list.clientHeight) list.scrollTop = item.offsetTop + item.offsetHeight - list.clientHeight;
    }, [open, index]);
    return listRef;
}

function EffortMeter({ level, sent }: { level: EffortLevel; sent: EffortLevel }) {
    const at = EFFORT_ORDER.indexOf(level);
    return (
        <span className="relative inline-flex items-end gap-px h-3" aria-hidden="true">
            {EFFORT_ORDER.slice(1).map((step, i) => (
                <span
                    key={step}
                    className={`w-[3px] rounded-pill ${i < at ? "" : "bg-rule-strong"}`}
                    style={{ height: `${5 + i * 2}px`, background: i < at ? effortColor(level) : undefined }}
                />
            ))}
            {sent !== level && <span className="absolute -top-0.5 -end-1 size-1.5 rounded-pill" style={{ background: effortColor(sent) }} />}
        </span>
    );
}

export function Composer({
    model,
    chat,
    surface,
    settings,
    unavailable: downloading,
    input,
    setInput,
    attachedFiles,
    fileErrors,
    notice,
    micState,
    micAnalyser,
    micDetail,
    slashMatches,
    expandCommands,
    activeSlashIndex,
    modelProvider,
    thinkingUnavailable,
    toolsUnavailable,
    permissionMode,
    contextView,
    compacting,
    acceptAttribute,
    tightToolbar,
    speechSupported,
    variant = "dock",
    t,
    onSendMessage,
    onStopGeneration,
    onSelectModel,
    onCompare,
    onOpenSettings,
    onPatchSettings,
    noLimits = false,
    onNoLimits,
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
    pickFiles,
    setCompactLimit,
    clearAttachments,
    workContext,
}: ComposerProps) {
    const inputRef = useRef<HTMLTextAreaElement>(null);
    const fileInputRef = useRef<HTMLInputElement>(null);
    const [openMenu, setOpenMenu] = useState<OpenMenu>(null);
    const showPermission = surface === "code" && Boolean(permissionMode && onPermissionMode);
    const queueCtx = useContext(ComposerQueueContext);
    const queued = queueCtx?.chatId === chat.id ? queueCtx : null;
    const queue = queued?.queue ?? [];
    const [editing, setEditing] = useState<{ id: string; text: string } | null>(null);
    const [mention, setMention] = useState<Mention | null>(null);
    const [mentionIndex, setMentionIndex] = useState(0);
    const mentionHits = useMentionHits(mention?.query ?? null, workContext?.searchFiles);
    const mentioning = Boolean(mention) && mentionHits.length > 0 && slashMatches.length === 0;
    const mentionListRef = useActiveOptionInView(mentioning, mentionIndex);
    const slashListRef = useActiveOptionInView(slashMatches.length > 0, activeSlashIndex);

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

    const pickSlash = (id: string) => {
        const caret = runSlashCommand(id);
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
    }, [input]);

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

    // Max is locked in Chat only until picked once: picking it turns the allowance on.
    const lockedEfforts = EFFORT_ORDER.filter((level) => !allowedEfforts(surface, settings.allowMaxInChat).includes(level));
    const flashTimer = useRef<number | undefined>(undefined);
    // Ctrl+Shift+E steps to the next level and shows the slider for a moment, unless motion is reduced.
    const cycleEffort = useEffectEvent(() => {
        const next = nextEffort(settings.effort, { mode: surface, allowMaxInChat: settings.allowMaxInChat });
        onPatchSettings({ effort: next });
        if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
        setOpenMenu("effort");
        window.clearTimeout(flashTimer.current);
        flashTimer.current = window.setTimeout(() => setOpenMenu((current) => (current === "effort" ? null : current)), 1200);
    });
    useEffect(() => () => window.clearTimeout(flashTimer.current), []);

    // Claude Code's menu keys: Ctrl+Shift+M mode, Ctrl+Shift+E effort, Ctrl+Shift+I model.
    useEffect(() => {
        const onKey = (event: KeyboardEvent) => {
            if (!modHeld(event) || !event.shiftKey || event.altKey) return;
            const key = event.key.toLowerCase();
            if (key === "e" && !thinkingUnavailable) {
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
    }, [showPermission, thinkingUnavailable, settings.effort, settings.allowMaxInChat, surface]);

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
    const cloudModels = useProviderGroups().length > 0;
    const noModel = !model && !downloading;
    const slowModel = useSlowModel(model);
    const unavailable = downloading ?? (noModel ? t(cloudModels ? "composerPickModel" : "composerNoModel") : undefined);

    // Without a queue to hand the text to, typing during a reply keeps its old meaning: stop.
    const sendWhileGenerating = (mode: "queue" | "steer" | "now") => {
        if (!queued) {
            onStopGeneration();
            return;
        }
        const text = input.trim();
        if (!text && attachedFiles.length === 0) return;
        const content = isBinary(text) ? "[Invalid text input removed]" : text;
        // A steer note carries no attachments, so files fall back to the queue.
        if (mode === "queue" || (mode === "steer" && attachedFiles.length > 0)) queued.enqueue(content, attachedFiles);
        else if (mode === "steer") queued.steer(content);
        else queued.sendNow(content, attachedFiles);
        setInput("");
        localStorage.removeItem(draftKeyFor(chat, surface));
        clearAttachments();
    };

    const saveEdit = () => {
        if (!editing) return;
        const text = editing.text.trim();
        if (text) queued?.editQueued(editing.id, text);
        setEditing(null);
        inputRef.current?.focus();
    };

    const handleSubmit = (e?: React.FormEvent) => {
        e?.preventDefault();
        if (chat.isGenerating) {
            sendWhileGenerating("steer");
            return;
        }
        if (unavailable) return;

        let sanitizedInput = input.trim();
        if (isBinary(sanitizedInput)) {
            sanitizedInput = "[Invalid text input removed]";
        }

        if (!sanitizedInput && attachedFiles.length === 0) return;

        const command = parseSlashArgument(sanitizedInput);
        if (command?.id === "compact-limit") {
            if (setCompactLimit(command.argument)) {
                setInput("");
                localStorage.removeItem(draftKeyFor(chat, surface));
            }
            return;
        }

        // /image asks the chat model for a picture; the model writes the prompt and calls the image tool.
        let typedText: string | undefined;
        if (command?.id === "image") sanitizedInput = `Generate an image: ${command.argument}`;
        else if (expandCommands) {
            const expanded = expandCommands(sanitizedInput);
            if (expanded !== sanitizedInput) {
                typedText = sanitizedInput;
                sanitizedInput = expanded;
            }
        }

        onSendMessage(sanitizedInput, attachedFiles, typedText);
        setInput("");
        localStorage.removeItem(draftKeyFor(chat, surface));
        // Sent with this message; left in place they would ride along on the next one.
        clearAttachments();
    };

    const webMode = toolsUnavailable ? "off" : settings.webMode;
    const plusItems: MenuEntry[] = [
        {
            id: "attach",
            label: t("addFiles"),
            icon: <Icon name="file-arrow-up" size={16} />,
            onSelect: () => (pickFiles ? void pickFiles() : fileInputRef.current?.click()),
        },
        {
            id: "folder",
            label: t("addFolder"),
            icon: <Icon name="folder-simple-plus" size={16} />,
            onSelect: () => onOpenSettings("library"),
        },
        ...(surface === "code"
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
        { type: "separator", id: "web-sep" },
        { type: "heading", id: "web", label: t("webAccess") },
        ...WEB_MODE_ORDER.map<MenuEntry>((mode) => ({
            id: `web-${mode}`,
            label: t(WEB_MODE_LABELS[mode]),
            checked: webMode === mode,
            disabled: toolsUnavailable && mode !== "off",
            title: toolsUnavailable ? `${displayModelName(model)} ${t("toolsNotNative")}` : undefined,
            onSelect: () => onPatchSettings({ webMode: mode }),
        })),
    ];

    // What a turn actually sends can be lower than the level picked (Chat caps Max): say so on the pill.
    const sentLevel = effectiveEffort({
        asked: settings.effort,
        mode: surface,
        allowMaxInChat: settings.allowMaxInChat,
        canThink: true,
        supported: null,
        slowBlocksThinking: false,
    }).sent;
    const sentNote = sentLevel !== settings.effort ? ` · ${t("effortSentAs").replace("{level}", t(EFFORT_LABELS[sentLevel]))}` : "";

    const modelGlyph = modelProvider ? (
        <ProviderIcon type={modelProvider.type} name={modelProvider.label} size="w-4 h-4" />
    ) : isRemote(model) ? (
        <Icon name="cloud" size={16} />
    ) : (
        <Logo className="w-4 h-4" />
    );

    const canSend = (input.trim() !== "" || attachedFiles.length > 0) && !unavailable;
    const micBusy = micState === "loading" || micState === "transcribing";
    const micLabel =
        micState === "recording"
            ? t("listening")
            : micState === "loading"
              ? `${t("loadingSpeechModel")} ${micDetail}`
              : micState === "transcribing"
                ? t("transcribing")
                : t("voiceInput");

    return (
        <div data-region="composer" tabIndex={-1} className={variant === "dock" ? "px-4 pb-4 pt-2 bg-surface-canvas z-10" : "w-full"}>
            <div className={`${variant === "dock" ? "max-w-[var(--chat-column)]" : "max-w-[720px]"} mx-auto relative`}>
                {mentioning && (
                    <div
                        ref={mentionListRef}
                        role="listbox"
                        aria-label={t("mentionFiles")}
                        className="absolute bottom-full mb-2 start-0 end-0 z-40 py-1 max-h-80 overflow-y-auto rounded-sm bg-surface-base shadow-elev-1 float-in"
                    >
                        {mentionHits.map((path, index) => {
                            const cut = path.lastIndexOf("/") + 1;
                            return (
                                <button
                                    key={path}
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
                                    <Icon name="file" size={16} className="flex-shrink-0 text-text-tertiary" />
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
                        role="listbox"
                        aria-label={t("slashCommands")}
                        className="absolute bottom-full mb-2 start-0 end-0 z-40 py-1 max-h-80 overflow-y-auto rounded-sm bg-surface-base shadow-elev-1 float-in"
                    >
                        {slashMatches.map((command, index) => (
                            <button
                                key={command.id}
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
                                    <span className="flex-shrink-0 rounded px-1 text-[0.6875rem] text-text-tertiary border border-rule">{command.badge}</span>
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

                {surface === "code" && <SandboxNotice t={t} yolo={permissionMode === "auto"} />}
                {surface === "code" && <SandboxGitNotice t={t} />}

                {slowModel && surface === "code" && (
                    <p role="status" className="mb-2 px-1 text-[0.8125rem] text-text-secondary">
                        {t("slowCodeNotice")}
                    </p>
                )}

                {queued && queue.length > 0 && (
                    <QueueCard
                        queue={queue}
                        editing={editing}
                        setEditing={setEditing}
                        saveEdit={saveEdit}
                        onMove={queued.moveQueued}
                        onSendNow={queued.sendQueuedNow}
                        onRemove={queued.removeQueued}
                        onClear={() => queue.forEach((item) => queued.removeQueued(item.id))}
                        t={t}
                    />
                )}
                {queued && chat.isGenerating && (
                    <p className="mb-2 flex flex-wrap items-center gap-x-3 gap-y-1 px-1 text-[0.75rem] text-text-secondary">
                        <span className="inline-flex items-center gap-1.5"><Kbd>{keyLabel("Enter")}</Kbd>{t("queueKeyNext")}</span>
                        <span className="inline-flex items-center gap-1.5"><Kbd>{keyLabel("Mod+Enter")}</Kbd>{t("queueKeyQueue")}</span>
                        <span className="inline-flex items-center gap-1.5"><Kbd>{keyLabel("Mod+Shift+Enter")}</Kbd>{t("queueKeyInterrupt")}</span>
                    </p>
                )}

                <form
                    onSubmit={handleSubmit}
                    className="relative flex flex-col rounded-lg bg-surface-base border border-rule focus-within:border-rule-strong transition-colors duration-120"
                >
                    {chat.isGenerating && (
                        <div className="absolute inset-x-4 top-0 pointer-events-none">
                            <Fuse label={t("working")} />
                        </div>
                    )}

                    <div className="overflow-hidden rounded-t-lg flex-shrink-0">
                        <RemoteFilesNotice
                            model={model}
                            provider={modelProvider?.label}
                            inProject={surface === "code" && Boolean(onProjectMemory)}
                            t={t}
                        />
                        <StarNotice generating={chat.isGenerating} t={t} />
                    </div>

                    {(notice || fileErrors.length > 0 || attachedFiles.length > 0) && (
                        <div className="px-3 pt-2.5 pb-1 flex flex-col gap-1.5">
                            {/* Image and video tiles */}
                            {attachedFiles.some(isTile) && (
                                <div className="flex flex-wrap gap-2">
                                    {attachedFiles.filter(isTile).map((file, idx) => {
                                        const video = videoRefOf(file);
                                        const onDelete = () => removeFile(attachedFiles.indexOf(file));
                                        return video ? (
                                            <VideoTile key={`tile-${idx}`} video={video} t={t} onDelete={onDelete} />
                                        ) : (
                                            <ImagePreview key={`tile-${idx}`} src={file.content} alt={file.name} onDelete={onDelete} size="md" />
                                        );
                                    })}
                                </div>
                            )}
                            {/* Non-image file chips */}
                            {(notice ||
                                fileErrors.length > 0 ||
                                attachedFiles.some((f) => !isTile(f))) && (
                                <div className="flex flex-wrap gap-1.5">
                                    {notice && (
                                        <span role="status" className="inline-flex items-center gap-1.5 h-6 px-2 rounded-pill bg-surface-tint text-[0.75rem] text-text-secondary">
                                            <Icon name="check" size={16} />
                                            {notice}
                                        </span>
                                    )}
                                    {fileErrors.map((message) => (
                                        <span
                                            key={message}
                                            role="alert"
                                            className="inline-flex items-center gap-1.5 h-6 px-2 rounded-pill bg-danger/10 text-[0.75rem] text-danger"
                                        >
                                            <Icon name="warning-circle" size={16} />
                                            {message}
                                        </span>
                                    ))}
                                    {attachedFiles
                                        .filter((file) => !isTile(file))
                                        .map((file, idx) => (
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
                            {input.endsWith("\n") ? "\u200b" : null}
                        </div>
                    )}
                    <textarea
                        ref={inputRef}
                        value={input}
                        aria-label={t("messageModel")}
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
                                if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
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
                                if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) {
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
                            if (e.key === "ArrowUp" && !input && queue.length > 0) {
                                e.preventDefault();
                                const last = queue[queue.length - 1];
                                setEditing({ id: last.id, text: last.content });
                                return;
                            }
                            if (e.key === "Enter" && modHeld(e)) {
                                e.preventDefault();
                                if (chat.isGenerating) sendWhileGenerating(e.shiftKey ? "now" : "queue");
                                else handleSubmit();
                                return;
                            }
                            // On macOS Ctrl stays with the system, so Ctrl+Enter is not a send there.
                            if (e.key === "Enter" && !e.shiftKey && !e.ctrlKey) {
                                e.preventDefault();
                                if (chat.isGenerating) sendWhileGenerating("steer");
                                else handleSubmit();
                            }
                        }}
                        placeholder={unavailable ?? t(workContext?.searchFiles ? "composerPlaceholderCode" : chat.messages.length > 0 ? "composerReply" : "composerPlaceholder")}
                        className="w-full bg-transparent px-4 pt-3.5 pb-1 text-[0.9375rem] leading-6 text-text-primary placeholder:text-text-secondary resize-none overflow-y-auto focus:outline-none"
                        rows={1}
                        style={{ minHeight: variant === "home" ? "72px" : "48px", maxHeight: `${MAX_INPUT_HEIGHT}px` }}
                    />
                    </div>

                    {/* When the row runs out of room the controls wrap to a second line instead of losing their labels. */}
                    <div className="flex flex-wrap items-center gap-1 px-2 pb-2 pt-1 min-w-0">
                        <input
                            type="file"
                            multiple
                            accept={acceptAttribute}
                            ref={fileInputRef}
                            className="hidden"
                            onChange={handleFileChange}
                        />
                        <Menu
                            label={t("composerAdd")}
                            side="top"
                            items={plusItems}
                            trigger={(props) => (
                                <IconButton {...props} name="plus" label={t("composerAdd")} size="dense" />
                            )}
                        />

                        {showPermission && (
                            <PermissionPicker
                                mode={permissionMode!}
                                {...menuState("permission")}
                                onPick={onPermissionMode!}
                                toolsUnavailable={toolsUnavailable}
                                t={t}
                            />
                        )}

                        <div className="ms-auto flex flex-wrap items-center justify-end gap-1 min-w-0">
                            {noLimits && onNoLimits ? (
                                <Chip
                                    selected
                                    icon={<Icon name="shield-warning" size={16} />}
                                    label={tightToolbar ? <span className="sr-only">{t("noLimits")}</span> : t("noLimits")}
                                    title={isUnrestricted(model) ? t("noLimitsActive") : `${t("noLimitsPromptOnly")} ${t("noLimitsActive")}`}
                                    onClick={() => onNoLimits(false)}
                                />
                            ) : null}
                            {thinkingUnavailable ? (
                                <Chip
                                    disabled
                                    icon={<Icon name="brain" size={16} />}
                                    label={t("effortOff")}
                                    title={`${displayModelName(model)} ${t("thinkingNotSupported")}`}
                                />
                            ) : (
                                <Popover
                                    label={t("effort")}
                                    side="top"
                                    align="end"
                                    className="p-3"
                                    {...menuState("effort")}
                                    trigger={(props) => (
                                        <Chip
                                            {...props}
                                            dropdown
                                            icon={<EffortMeter level={settings.effort} sent={sentLevel} />}
                                            className="max-w-[180px] min-w-0 shrink"
                                            label={
                                                tightToolbar ? (
                                                    <span className="sr-only">{t(EFFORT_LABELS[settings.effort])}</span>
                                                ) : (
                                                    t(EFFORT_LABELS[settings.effort])
                                                )
                                            }
                                            title={`${t("effort")}: ${t(EFFORT_LABELS[settings.effort])} (${keyLabel("Mod+Shift+E")})${sentNote}`}
                                        />
                                    )}
                                >
                                    {() => (
                                        <EffortSlider
                                            value={settings.effort}
                                            onChange={(effort) => onPatchSettings({ effort })}
                                            locked={lockedEfforts}
                                            onLockedPick={(effort) => onPatchSettings({ effort, allowMaxInChat: true })}
                                            t={t}
                                        />
                                    )}
                                </Popover>
                            )}

                            <Popover
                                label={t("model")}
                                side="top"
                                align="end"
                                className="w-72 p-2 flex flex-col gap-2"
                                {...menuState("model")}
                                trigger={(props) => (
                                    <Chip
                                        {...props}
                                        dropdown
                                        icon={modelGlyph}
                                        className="max-w-[220px] min-w-0 shrink"
                                        label={
                                            tightToolbar ? (
                                                <span className="sr-only">{modelLabel(model)}</span>
                                            ) : (
                                                modelLabel(model)
                                            )
                                        }
                                        title={`${modelProvider ? `${modelProvider.label} · ` : ""}${displayModelName(model)} (${keyLabel("Mod+Shift+I")})`}
                                    />
                                )}
                            >
                                {(close) => (
                                    <>
                                        <ModelChoices
                                            open
                                            model={model}
                                            onPick={(name) => {
                                                onSelectModel(name);
                                                close();
                                            }}
                                            favorites={settings.favoriteModels}
                                            onToggleFavorite={(name) =>
                                                onPatchSettings({ favoriteModels: toggleFavoriteModel(settings.favoriteModels, name) })
                                            }
                                            t={t}
                                        />
                                        <div className="border-t border-rule -mx-2" />
                                        <div className="flex items-center gap-1">
                                            {(["models", "providers"] as const).map((tab) => (
                                                <button
                                                    key={tab}
                                                    type="button"
                                                    onClick={() => {
                                                        close();
                                                        onOpenSettings(tab);
                                                    }}
                                                    className="flex-1 inline-flex items-center justify-center gap-1 px-1.5 py-0.5 rounded-xs text-[0.6875rem] text-text-secondary hover:text-text-primary hover:bg-surface-raised"
                                                >
                                                    <Icon name={tab === "models" ? "cpu" : "plug"} size={12} />
                                                    {t(tab === "models" ? "manageModels" : "providers")}
                                                </button>
                                            ))}
                                        </div>
                                        {onCompare && (
                                            <button
                                                type="button"
                                                disabled={chat.isGenerating}
                                                title={chat.isGenerating ? t("compareBusy") : undefined}
                                                onClick={() => {
                                                    close();
                                                    onCompare();
                                                }}
                                                className="inline-flex items-center justify-center gap-1 px-1.5 py-0.5 rounded-xs text-[0.6875rem] text-text-secondary hover:text-text-primary hover:bg-surface-raised disabled:opacity-40 disabled:cursor-not-allowed"
                                            >
                                                <Icon name="git-diff" size={12} />
                                                {t("compareModels")}
                                            </button>
                                        )}
                                    </>
                                )}
                            </Popover>

                            {surface === "code" && (
                                <ContextWheel
                                    view={contextView}
                                    t={t}
                                    compacting={compacting}
                                    onCompact={onCompact ? () => void onCompact() : undefined}
                                    onOpenUsage={onOpenUsage}
                                />
                            )}

                            {micState === "recording" && micAnalyser && !tightToolbar && <MicWave analyser={micAnalyser} />}

                            {speechSupported && (
                                <IconButton
                                    name={micState === "recording" ? "microphone-slash" : micBusy ? "circle-notch" : "microphone"}
                                    label={micLabel}
                                    size="dense"
                                    disabled={micBusy}
                                    onClick={handleMicClick}
                                    className={`${micBusy ? "[&_svg]:animate-spin" : ""} ${micState === "recording" ? "!text-danger" : ""}`}
                                />
                            )}

                            {chat.isGenerating ? (
                                // Stop appears where Send was, so the second click of a double-click on Send lands here.
                                <IconButton data-stop="true" name="stop" filled label={t("stopGenerating")} shortcut="Esc" size="dense" variant="primary" onClick={(e) => e.detail < 2 && onStopGeneration()} />
                            ) : (
                                <IconButton
                                    type="submit"
                                    name="arrow-up"
                                    label={t("send")}
                                    size="dense"
                                    variant="primary"
                                    disabled={!canSend}
                                    title={unavailable ?? t("send")}
                                />
                            )}
                        </div>
                    </div>
                </form>

                {workContext && (
                    <div className="mt-2 flex flex-wrap items-center gap-1.5 px-1">
                        {workContext.onSelectProject && workContext.projects ? (
                            <Popover
                                label={t("projects")}
                                side="top"
                                align="start"
                                className="w-60 p-1.5 flex flex-col gap-0.5"
                                trigger={(props) => (
                                    <Chip
                                        {...props}
                                        size="dense"
                                        dropdown
                                        label={workContext.folder}
                                        title={workContext.folder}
                                        icon={<Icon name="folder-simple" size={14} />}
                                        className="max-w-[16rem]"
                                    />
                                )}
                            >
                                {(close) => (
                                    <>
                                        <div className="max-h-56 overflow-y-auto flex flex-col gap-0.5">
                                            {workContext.projects!.map((project) => {
                                                const current = project.id === workContext.activeProjectId;
                                                return (
                                                    <button
                                                        key={project.id}
                                                        type="button"
                                                        aria-current={current || undefined}
                                                        onClick={() => {
                                                            close();
                                                            if (!current) workContext.onSelectProject!(project.id);
                                                        }}
                                                        className={`w-full flex items-center gap-2 px-2 py-1 rounded-xs text-start text-[0.8125rem] transition-colors hover:bg-surface-raised ${current ? "bg-surface-tint font-medium" : ""}`}
                                                    >
                                                        <Icon name="folder-simple" size={14} />
                                                        <span className="flex-1 min-w-0 truncate">{project.name}</span>
                                                        {current && <Icon name="check" size={14} />}
                                                    </button>
                                                );
                                            })}
                                        </div>
                                        <div className="border-t border-rule -mx-1.5 my-0.5" />
                                        {[
                                            { id: "new", icon: "plus", label: t("newProject"), run: workContext.onNewProject },
                                            { id: "files", icon: "folder-open", label: t("showProjectFiles"), run: workContext.onShow },
                                        ]
                                            .filter((item) => item.run)
                                            .map((item) => (
                                                <button
                                                    key={item.id}
                                                    type="button"
                                                    onClick={() => {
                                                        close();
                                                        item.run!();
                                                    }}
                                                    className="w-full flex items-center gap-2 px-2 py-1 rounded-xs text-start text-[0.75rem] text-text-secondary hover:text-text-primary hover:bg-surface-raised"
                                                >
                                                    <Icon name={item.icon as never} size={13} />
                                                    {item.label}
                                                </button>
                                            ))}
                                    </>
                                )}
                            </Popover>
                        ) : (
                            <Chip
                                size="dense"
                                label={workContext.folder}
                                title={workContext.folder}
                                icon={<Icon name="folder-simple" size={14} />}
                                onClick={workContext.onShow}
                                className="max-w-[16rem]"
                            />
                        )}
                        {workContext.branch && (
                            <Chip
                                size="dense"
                                label={<span className="font-mono">{workContext.branch}</span>}
                                title={workContext.branch}
                                icon={<Icon name="git-branch" size={14} />}
                                onClick={workContext.onShow}
                                className="max-w-[16rem]"
                            />
                        )}
                    </div>
                )}
            </div>
        </div>
    );
}
