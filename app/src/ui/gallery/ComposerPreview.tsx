import { commandRanges } from "../../chat/slashCommands";
import { useState } from "react";
import { Composer, type ComposerProps, type WorkContext } from "../../chat/Composer";
import { translations } from "../../translations";
import type { AppSettings, ChatSession, EffortLevel, PermissionMode } from "../../types";
import type { ContextWindowView } from "../../agent/contextBreakdown";

const noop = () => {};

const VIEW = {
    measured: true,
    exact: true,
    usedTokens: 18_400,
    windowTokens: 64_000,
    percent: 28.75,
    rows: [],
    compactAtTokens: 52_000,
    compactSource: "auto",
    details: { toolCount: 12, skillCount: 3, loadedSkills: [] },
} as unknown as ContextWindowView;

/* Dev-only: the composer in its home and docked forms, with stubbed session state. */
const FILES = ["src/chat/Composer.tsx", "src/chat/mentions.ts", "src/ui/gallery/ComposerPreview.tsx", "docs/UI-OVERHAUL-PLAN.md"];

const PROJECT: WorkContext = {
    folder: "draggy",
    branch: "ui-overhaul",
    onShow: noop,
    searchFiles: async (name) => FILES.filter((path) => path.toLowerCase().includes(name.toLowerCase())),
};

export function ComposerPreview({
    generating = false,
    variant = "dock",
    workContext = PROJECT,
    onOpenSettings = noop,
    runSlashCommand = noop,
    language = "en",
    narrow = false,
    model = "qwen3:8b",
    unavailable,
    onSelectModel = noop,
    onSendMessage = noop,
    onStopGeneration = noop,
    clearAttachments = noop,
    refusedFiles = [],
    dismissRefused = noop,
    attachedFiles = [{ name: "screenshot.png", type: "image/png" }] as unknown as ComposerProps["attachedFiles"],
    pickFiles,
    reading = [],
    remarks = 0,
    stopReading = noop,
    noLimits,
    onNoLimits,
    effort = "medium",
    toolsUnavailable = false,
    thinkingUnavailable = false,
    modelInfo = null,
    surface = "code",
    imageReady,
    slashMatches = [],
}: {
    generating?: boolean;
    variant?: "home" | "dock";
    workContext?: WorkContext;
    onOpenSettings?: (tab: string) => void;
    runSlashCommand?: (id: string) => void;
    language?: keyof typeof translations;
    /** As the composer looks in a narrow column, where the controls wrap. */
    narrow?: boolean;
    /** Empty for a first run with no model loaded. */
    model?: string;
    /** Why sending is held back, such as a model still downloading. */
    unavailable?: string;
    onSelectModel?: (name: string) => void;
    onSendMessage?: ComposerProps["onSendMessage"];
    onStopGeneration?: () => void;
    clearAttachments?: () => void;
    refusedFiles?: string[];
    dismissRefused?: (message: string) => void;
    attachedFiles?: ComposerProps["attachedFiles"];
    noLimits?: boolean;
    onNoLimits?: (on: boolean) => void;
    pickFiles?: ComposerProps["pickFiles"];
    reading?: ComposerProps["reading"];
    remarks?: number;
    stopReading?: ComposerProps["stopReading"];
    /** The thinking level it starts at. */
    effort?: EffortLevel;
    /** A model without tools, which turns the Code tab to its warning. */
    toolsUnavailable?: boolean;
    /** A model without thinking, whose control asks before it turns thinking on. */
    thinkingUnavailable?: boolean;
    modelInfo?: ComposerProps["modelInfo"];
    surface?: "chat" | "code";
    imageReady?: boolean;
    slashMatches?: ComposerProps["slashMatches"];
}) {
    const t = (key: string) => translations[language][key] || translations.en[key] || key;
    const [input, setInput] = useState("");
    const [settings, setSettings] = useState({ effort, webMode: "on", language, allowMaxInChat: true } as AppSettings);
    const [mode, setMode] = useState<PermissionMode>("smart");

    const props = {
        model,
        unavailable,
        chat: { id: "preview", title: "", messages: [], updatedAt: 0, isGenerating: generating } as ChatSession,
        surface,
        settings,
        input,
        setInput,
        attachedFiles,
        fileErrors: [],
        refusedFiles,
        dismissRefused,
        notice: null,
        micState: "idle",
        micDetail: "",
        slashMatches,
        imageReady,
        activeSlashIndex: 0,
        modelInfo,
        modelProvider: null,
        thinkingUnavailable,
        toolsUnavailable,
        permissionMode: mode,
        contextView: VIEW,
        compacting: false,
        acceptAttribute: "*",
        tightToolbar: narrow,
        speechSupported: true,
        variant,
        t,
        onSendMessage,
        onStopGeneration,
        onSelectModel,
        onOpenSettings,
        onPatchSettings: (patch: Partial<AppSettings>) => setSettings((s) => ({ ...s, ...patch })),
        onPermissionMode: setMode,
        removeFile: noop,
        clearAttachments,
        handleMicClick: noop,
        runSlashCommand,
        setSlashIndex: noop,
        setCaret: noop,
        chipRanges: commandRanges(input, { surface: "code" }),
        onPaste: noop,
        onDrop: noop,
        processFiles: async () => {},
        pickFiles,
        reading,
        remarks,
        stopReading,
        setCompactLimit: () => false,
        workContext: surface === "code" ? workContext : undefined,
        noLimits,
        onNoLimits,
    } as unknown as ComposerProps;

    return narrow ? (
        <div style={{ width: 360 }}>
            <Composer {...props} />
        </div>
    ) : (
        <Composer {...props} />
    );
}
