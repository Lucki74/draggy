import { personaOf, talkSettings } from "../chat/personas";
import React from "react";
import ChatScreen from "../ChatScreen";
import TalkScreen from "../TalkScreen";
import Explorer from "../files/Explorer";
import { OpenFileContext, ProjectRootContext } from "../chat/openFileContext";
import { OpenDiffContext } from "../chat/openDiffContext";
import { ErrorHelpContext } from "../chat/errorHelp";
import { relativePaths } from "../chat/mentions";
import { ComposerQueueContext, type ComposerQueue } from "../chat/composerQueue";
import { folderName, permissionModeOf } from "../workspaces";
import { shouldShowStrip } from "../project/gitView";
import CodeHome from "./CodeHome";
import type { ProjectPage } from "./ProjectHome";
import DownloadBar from "../onboarding/DownloadBar";
import { noticesOver } from "../ui/notices";
import type { FirstDownload } from "../onboarding/useFirstDownload";
import type { ChatPreview } from "./chatLoading";
import type { AppMode } from "./modes";
import type { ViewMode } from "./AppShell";
import type {
    AppSettings,
    ApprovalAnswer,
    Attachment,
    ChatSession,
    GitStatus,
    InstalledSkill,
    PermissionMode,
    Workspace,
} from "../types";
import type { ContextMeasurement } from "../agent/agentLoop";
import { withoutMarks } from "../research/webMarks";
import type { CompactOutcome } from "../agent/taskManager";
import type { Utterance } from "../voice/conversation";
import type { OpenSettings } from "../settings/pages";

export interface MainColumnProps {
    arrivingModel?: FirstDownload;
    engineInstall?: FirstDownload;
    settings: AppSettings;
    t: (key: string) => string;
    viewMode: ViewMode;
    mode: AppMode;
    codeHome: boolean;
    projects: Workspace[];
    active: Workspace;
    canvasPath: string | null;
    /** Set inside a project in Chat, whose empty chat is the project's page. */
    projectPage?: ProjectPage;
    currentChatId: string | null;
    currentSession?: ChatSession;
    /** Messages to show until those of the chat are read. */
    preview?: ChatPreview;
    openedAt: number;
    turnModel: string;
    skills: InstalledSkill[];
    effectiveSettings: AppSettings;
    gitStatus: GitStatus | null;
    seedPrompt?: string;
    observeWorkArea: (node: HTMLDivElement | null) => void;
    onSetTreeOpen: (open: boolean) => void;
    onSelectWorkspace: (id: string) => void;
    onNewProject: () => void;
    onOpenProjectMemory: () => void;
    onSelectFile: (path: string) => void;
    onSendMessage: (content: string, attachments?: Attachment[], typedText?: string) => void;
    agentErrors?: string[];
    /** A line above the composer, such as an interrupted research run in this chat. */
    chatNotice?: React.ReactNode;
    /** The browser agent's open questions, whichever chat asks. */
    siteQuestions?: React.ReactNode;
    onRegenerateChat: (idx: number) => void;
    onSwitchVersionChat: (mIdx: number, vIdx: number) => void;
    onEditMessageChat: (mIdx: number, content: string) => void;
    onForkChat?: (index: number) => void;
    onRewindChat?: (index: number) => void;
    onStopGeneration: () => void;
    onContinueGeneration: () => void;
    onApproval?: (approvalId: string, answer: ApprovalAnswer) => void;
    onRevert: (checkpointId: number) => Promise<boolean>;
    onInitProject?: () => void;
    onCompact: () => Promise<CompactOutcome>;
    composerQueue?: ComposerQueue;
    onOpenUsage: () => void;
    onMeasureContext: (
        draft: string,
        attachments: Attachment[],
        options: { signal: AbortSignal; allowLoad: boolean },
    ) => Promise<ContextMeasurement | null>;
    onSelectModel: (name: string) => void;
    onPickPersona: (personaId: string) => void;
    /** Opens the compare view, which sends one prompt to several models. */
    onCompare?: () => void;
    onToggleTemporary?: () => void;
    onOpenSettings: OpenSettings;
    onNewChat: () => void;
    /** Opens Talk from the empty chat's home. */
    onTalkTurn: (turn: Utterance) => void;
    /** Keeps what is picked on the Talk screen itself, such as the voice. */
    onUpdateSettings: (patch: Partial<AppSettings>) => void;
    onLeaveTalk: () => void;
    onSeedUsed?: () => void;
    patchFromComposer: (patch: Partial<AppSettings>) => void;
    noLimits?: boolean;
    imageReady?: boolean;
    onNoLimits?: (on: boolean) => void;
    preset?: string;
    onPreset?: (id: string | undefined) => void;
    onPermissionMode?: (next: PermissionMode, planReturn?: PermissionMode) => void;
    onOpenDiff?: (filePath?: string) => void;
    dockNode?: React.ReactNode;
    /** Something lies over the chat, so notices stand in the middle of the window instead. */
    covered?: boolean;
    /** The dock stands above the chat and not beside it. */
    dockAbove?: boolean;
}

/* Primary workspace column presenting transcripts, file trees, home or explorer screens. */
export function MainColumn({
    arrivingModel,
    engineInstall,
    settings,
    t,
    viewMode,
    mode,
    codeHome,
    projects,
    active,
    canvasPath,
    projectPage,
    currentChatId,
    currentSession,
    preview,
    openedAt,
    turnModel,
    skills,
    effectiveSettings,
    gitStatus,
    seedPrompt,
    observeWorkArea,
    onSetTreeOpen,
    onSelectWorkspace,
    onNewProject,
    onOpenProjectMemory,
    onSelectFile,
    onSendMessage,
    agentErrors,
    chatNotice,
    siteQuestions,
    onRegenerateChat,
    onSwitchVersionChat,
    onEditMessageChat,
    onForkChat,
    onRewindChat,
    onStopGeneration,
    onContinueGeneration,
    onApproval,
    onRevert,
    onInitProject,
    onCompact,
    composerQueue,
    onOpenUsage,
    onMeasureContext,
    onSelectModel,
    onPickPersona,
    onCompare,
    onToggleTemporary,
    onOpenSettings,
    onNewChat,
    onTalkTurn,
    onLeaveTalk,
    onUpdateSettings,
    onSeedUsed,
    patchFromComposer,
    noLimits,
    imageReady,
    onNoLimits,
    preset,
    onPreset,
    onPermissionMode,
    onOpenDiff,
    dockNode,
    covered = false,
    dockAbove = false,
}: MainColumnProps) {
    const workspaceId = active.id;
    const rootPath = active.rootPath;
    const searchFiles = React.useCallback(
        async (name: string) => {
            if (!rootPath) return [];
            const result = await window.draggy?.files?.search(workspaceId, { name, limit: 20 });
            return result?.success ? relativePaths(rootPath, result.hits ?? []) : [];
        },
        [workspaceId, rootPath],
    );

    if (arrivingModel && viewMode !== "settings") {
        // Rendered at top of main column
    }

    // A chat shares this column with the dock, so notices keep to the chat's own part of it.
    const showsChat = Boolean(currentChatId) && !codeHome && viewMode === "chat";

    return (
        <ComposerQueueContext.Provider value={composerQueue ?? null}>
        <div ref={covered || showsChat ? undefined : noticesOver} inert={viewMode === "settings"} className="flex-1 flex flex-col min-w-0 relative">
            {(arrivingModel ?? engineInstall) && viewMode !== "settings" && (
                <DownloadBar download={(arrivingModel ?? engineInstall)!} placement="top" language={settings.language} t={t} />
            )}
            {codeHome && viewMode !== "settings" ? (
                <CodeHome
                    projects={projects}
                    onOpenFolder={onNewProject}
                    onSelectProject={onSelectWorkspace}
                    t={t}
                />
            ) : viewMode === "files" ? (
                <Explorer
                    settings={settings}
                    workspace={active}
                    initialPath={canvasPath}
                />
            ) : viewMode === "talk" && mode === "chat" ? (
                <ErrorHelpContext.Provider value={{ model: settings.modelName, openSettings: onOpenSettings }}>
                <TalkScreen
                    key={`${currentChatId ?? "talk"}${currentSession?.unloaded ? " unloaded" : ""}`}
                    settings={talkSettings(settings, currentChatId ?? "", currentSession)}
                    instructions={personaOf(settings, currentChatId ?? "", currentSession)?.instructions}
                    seed={talkSeed(currentSession)}
                    onTurn={onTalkTurn}
                    onLeave={onLeaveTalk}
                    onUpdateSettings={onUpdateSettings}
                />
                </ErrorHelpContext.Provider>
            ) : currentChatId ? (
                <div ref={observeWorkArea} className={`flex-1 flex min-h-0 min-w-0 relative ${dockAbove ? "flex-col-reverse" : ""}`}>
                    <div ref={covered ? undefined : noticesOver} className="flex-1 min-w-[min(340px,100%)] min-h-0 flex">
                        <OpenDiffContext.Provider value={onOpenDiff ?? null}>
                        <OpenFileContext.Provider value={active.rootPath ? onSelectFile : null}>
                        <ProjectRootContext.Provider value={active.rootPath ?? null}>
                        <ChatScreen
                            key={mode}
                            model={turnModel}
                            chat={
                                currentSession || {
                                    id: currentChatId,
                                    title: t("newDiscussion"),
                                    messages: [],
                                    updatedAt: openedAt,
                                    isGenerating: false,
                                }
                            }
                            preview={preview?.messages}
                            projectPage={projectPage}
                            onSendMessage={onSendMessage}
                            agentErrors={agentErrors}
                            notice={chatNotice}
                            siteQuestions={siteQuestions}
                            onRegenerate={onRegenerateChat}
                            onSwitchVersion={onSwitchVersionChat}
                            onEditMessage={onEditMessageChat}
                            onFork={currentSession?.temporary ? undefined : onForkChat}
                            onToggleTemporary={onToggleTemporary}
                            onRewind={onRewindChat}
                            onStopGeneration={onStopGeneration}
                            onContinueGeneration={onContinueGeneration}
                            onApproval={onApproval}
                            onRevert={onRevert}
                            onProjectMemory={active.rootPath ? onOpenProjectMemory : undefined}
                            onInitProject={active.rootPath ? onInitProject : undefined}
                            onCompact={onCompact}
                            onOpenUsage={onOpenUsage}
                            onMeasureContext={onMeasureContext}
                            onSelectModel={onSelectModel}
                            onPickPersona={onPickPersona}
                            onCompare={currentSession?.temporary ? undefined : onCompare}
                            onOpenSettings={onOpenSettings}
                            onNewChat={onNewChat}
                            surface={mode}
                            skills={skills}
                            unavailable={preview?.problem ? t("composerChatUnread") : arrivingModel ? t("onbStillDownloading") : undefined}
                            seedDraft={mode === "chat" ? seedPrompt : undefined}
                            onSeedUsed={onSeedUsed}
                            settings={effectiveSettings}
                            onPatchSettings={patchFromComposer}
                            noLimits={noLimits}
                            imageReady={imageReady}
                            onNoLimits={onNoLimits}
                            preset={preset}
                            onPreset={onPreset}
                            permissionMode={mode === "code" ? permissionModeOf(active) : undefined}
                            planReturn={mode === "code" ? active.settings.planReturn : undefined}
                            onPermissionMode={onPermissionMode}
                            workContext={
                                mode === "code" && active.rootPath
                                    ? {
                                          folder: active.name || folderName(active.rootPath),
                                          branch: shouldShowStrip(gitStatus)
                                              ? gitStatus.detached
                                                  ? t("gitDetached")
                                                  : gitStatus.branch
                                              : null,
                                          missingFolder: gitStatus?.folderMissing ? active.rootPath : undefined,
                                          onShow: () => onSetTreeOpen(true),
                                          projects: projects.map((project) => ({
                                              id: project.id,
                                              name: project.name || (project.rootPath ? folderName(project.rootPath) : ""),
                                          })),
                                          activeProjectId: active.id,
                                          onSelectProject: onSelectWorkspace,
                                          onNewProject,
                                          onSandboxSettings: () => onOpenSettings("sandbox"),
                                          searchFiles,
                                      }
                                    : undefined
                            }
                        />
                        </ProjectRootContext.Provider>
                        </OpenFileContext.Provider>
                        </OpenDiffContext.Provider>
                    </div>

                    {viewMode !== "settings" && dockNode}
                </div>
            ) : (
                <div className="flex-1 flex items-center justify-center bg-[var(--bg-base)]" />
            )}
        </div>
        </ComposerQueueContext.Provider>
    );
}

/** What Talk hears of the chat before it, as plain turns. Failed turns are left out. */
function talkSeed(session?: ChatSession) {
    return (session?.messages ?? [])
        .filter((message) => (message.role === "user" || message.role === "assistant") && !message.failed)
        .map((message) => ({ role: message.role as "user" | "assistant", text: withoutMarks(message.textContent || message.content, message.steps) }));
}
