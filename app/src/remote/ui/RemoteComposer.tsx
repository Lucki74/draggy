import { useCallback, useEffect, useMemo, useRef, useState, type ClipboardEvent, type DragEvent } from "react";
import type { ModelGroup } from "../../ai/providers";
import type { AppMode } from "../../app/modes";
import { defaultSettings } from "../../app/settings";
import { Composer, type ComposerRemote, type WorkContext } from "../../chat/Composer";
import { ComposerQueueContext, type ComposerQueue } from "../../chat/composerQueue";
import type { FileBeingRead } from "../../chat/composerDrafts";
import { EnterSendsContext } from "../../chat/enterSendsContext";
import type { ContextWindowView } from "../../agent/contextBreakdown";
import type { ForcedCapability, ModelInfo } from "../../llama";
import type { AppSettings, Attachment, ChatSession, EffortLevel } from "../../types";
import type { RemoteModelGroup } from "../protocol";
import type { Draft } from "./draft";
import { photoAttachment } from "./photo";
import { modelNamed, useRemoteTools } from "./remoteContext";
import { MOUSE, useMedia } from "./useScreen";

const MOST_PHOTOS = 10;
const MOST_HITS = 8;
/** Below this the row under the field has no room for the model's name, as in the app. */
const TIGHT = "(max-width: 511px)";

export interface RemoteComposerProps {
  mode: AppMode;
  workspaceId: string;
  /** Null for a chat that the first message makes. */
  chatId: string | null;
  empty: boolean;
  draft: Draft;
  running: boolean;
  queue: { id: string; content: string }[];
  branch?: string;
  onDraft: (next: Draft | ((current: Draft) => Draft)) => void;
  /** The text as it goes out, which a command in the draft has written. */
  onSend: (text: string) => void;
  onStop: () => void;
  onUnqueue: (itemId: string) => void;
  onShowFiles: () => void;
  /** In the middle of a new chat, or under the messages. */
  variant?: "home" | "dock";
}

const nothing = () => undefined;
const NO_FILES: never[] = [];

/** How full the context is stays on the computer, so nothing of this is shown. */
const NO_CONTEXT: ContextWindowView = {
  measured: false,
  exact: false,
  usedTokens: 0,
  windowTokens: 0,
  percent: 0,
  rows: [],
  compactAtTokens: null,
  compactSource: null,
  details: {} as ContextWindowView["details"],
};

const capabilitiesOf = (model: { tools: boolean; thinking: boolean }) => [...(model.tools ? ["tools"] : []), ...(model.thinking ? ["thinking"] : [])];

/** The listing in the shape the app's own model menu reads. */
function givenModels(listed: RemoteModelGroup[] | null): ComposerRemote["models"] {
  const own = listed?.find((group) => group.id === "local");
  const others = listed?.filter((group) => group !== own) ?? [];
  return {
    installed: own?.models.map((model) => ({ name: model.ref, capabilities: capabilitiesOf(model) })) ?? [],
    groups: others.map(
      (group): ModelGroup => ({
        instanceId: group.id,
        label: group.label,
        kind: group.models.some((model) => model.cloud) ? "cloud" : "local",
        type: "",
        ready: true,
        models: group.models.map((model) => ({
          id: model.name,
          ref: model.ref,
          name: model.name,
          cloud: model.cloud,
          capabilities: capabilitiesOf(model),
          contextLength: null,
          maxOutputTokens: null,
          pinned: true,
          noise: false,
          override: null,
        })),
      }),
    ),
  };
}

/** The app's own message box, with what a paired device may do: text, photos, the model, the web, effort and permission. */
export function RemoteComposer(props: RemoteComposerProps) {
  const { mode, workspaceId, chatId, empty, draft, running, queue, branch, onDraft, onSend, onStop, onUnqueue, onShowFiles, variant } = props;
  const { connection, state, models, setModels, openPage, t, fail } = useRemoteTools();
  const enterSends = useMedia(MOUSE);
  const tight = useMedia(TIGHT);
  const [reading, setReading] = useState<FileBeingRead[]>([]);

  const choice = state.composer[mode];
  const model = modelNamed(models, choice.model);
  const project = state.projects.find((candidate) => candidate.id === workspaceId);

  const settings = useMemo<AppSettings>(
    () => ({ ...defaultSettings, language: state.language as AppSettings["language"], allowMaxInChat: state.allowMaxInChat, effort: choice.effort, webMode: choice.webMode, favoriteModels: [], personas: [], samplingPresets: [] }),
    [state.language, state.allowMaxInChat, choice.effort, choice.webMode],
  );
  const modelInfo = useMemo<ModelInfo | null>(
    () => (model ? { contextLength: null, parameterCount: null, quantization: null, capabilities: capabilitiesOf(model), forced: model.forced, cloud: model.cloud } : null),
    [model],
  );
  const chat = useMemo<ChatSession>(
    () => ({ id: chatId ?? `new:${workspaceId}`, title: "", messages: [], unloaded: empty ? undefined : true, updatedAt: 0, workspaceId, isGenerating: running }),
    [chatId, workspaceId, empty, running],
  );

  const force = async (ref: string, capability: ForcedCapability, on: boolean, carryOn?: () => void) => {
    try {
      setModels(await connection.call("models.force", { model: ref, capability, on }));
      carryOn?.();
    } catch (error) {
      fail(error);
    }
  };
  const set = (change: { model?: string; effort?: EffortLevel; webMode?: "on" | "off" }) => {
    connection.call("composer.set", { mode, ...change }).catch(fail);
  };

  const photoCount = useRef(0);
  useEffect(() => {
    photoCount.current = draft.photos.length;
  }, [draft.photos]);
  const addPhotos = async (files: File[]) => {
    const taken = files.slice(0, MOST_PHOTOS - draft.photos.length);
    const waiting = taken.map((file): FileBeingRead => ({ name: file.name, isMedia: true, takenOut: new AbortController() }));
    setReading((before) => [...before, ...waiting]);
    const results = await Promise.allSettled(taken.map(photoAttachment));
    setReading((before) => before.filter((file) => !waiting.includes(file)));
    const photos = results.flatMap((result, at) => (result.status === "fulfilled" && !waiting[at].takenOut.signal.aborted ? [result.value] : []));
    const unreadable = results.filter((result) => result.status === "rejected").length;
    // Reading a photo takes a moment, and what was typed or added meanwhile stays.
    const tooMany = photoCount.current + files.length - unreadable > MOST_PHOTOS;
    onDraft((current) => ({ ...current, photos: [...current.photos, ...photos].slice(0, MOST_PHOTOS) }));
    if (tooMany) fail(new Error(t("remotePhotoLimit").replace("{count}", String(MOST_PHOTOS))));
    else if (unreadable) fail(new Error(t("unreadableImage")));
  };
  const takePhotos = (event: ClipboardEvent | DragEvent, files: FileList) => {
    const images = [...files].filter((file) => file.type.startsWith("image/"));
    if (!images.length) return;
    event.preventDefault();
    void addPhotos(images);
  };

  // The computer lists one folder at a time, so a name is looked for in the folder typed so far.
  const searchFiles = useCallback(
    async (query: string) => {
      const cut = query.lastIndexOf("/") + 1;
      const folder = query.slice(0, cut);
      const wanted = query.slice(cut).toLowerCase();
      const entries = await connection.call("files.list", { workspaceId, path: folder.replace(/\/$/, "") });
      return entries
        .filter((entry) => entry.name.toLowerCase().includes(wanted))
        .slice(0, MOST_HITS)
        .map((entry) => `${folder}${entry.name}${entry.isDirectory ? "/" : ""}`);
    },
    [connection, workspaceId],
  );
  const workContext: WorkContext | undefined = project && { folder: project.name, branch, onShow: onShowFiles, searchFiles };

  const sendText = (text: string, attachments?: Attachment[]) => {
    if (text || attachments?.length) onSend(text);
  };
  // What is sent during a reply waits for its end on the computer.
  const composerQueue: ComposerQueue = {
    chatId: chat.id,
    running,
    queue,
    enqueue: sendText,
    steer: sendText,
    sendNow: sendText,
    removeQueued: onUnqueue,
  };

  return (
    <EnterSendsContext value={enterSends}>
      <ComposerQueueContext value={composerQueue}>
        <Composer
          variant={variant}
          model={choice.model}
          chat={chat}
          surface={mode}
          settings={settings}
          input={draft.text}
          setInput={(next) => onDraft((current) => ({ ...current, text: typeof next === "function" ? next(current.text) : next }))}
          attachedFiles={draft.photos}
          reading={reading}
          remarks={0}
          fileErrors={NO_FILES}
          refusedFiles={NO_FILES}
          dismissRefused={nothing}
          notice={null}
          micState="idle"
          micDetail=""
          slashMatches={NO_FILES}
          activeSlashIndex={0}
          modelInfo={modelInfo}
          thinkingUnavailable={model ? !model.thinking : false}
          toolsUnavailable={model ? !model.tools : false}
          permissionMode={project?.permissionMode}
          onPermissionMode={project && ((next) => void connection.call("projects.permission", { workspaceId, mode: next }).catch(fail))}
          contextView={NO_CONTEXT}
          compacting={false}
          acceptAttribute="image/*"
          tightToolbar={tight}
          speechSupported={false}
          t={t}
          onSendMessage={sendText}
          onStopGeneration={onStop}
          onSelectModel={(name) => set({ model: name })}
          onOpenSettings={(tab) => openPage(tab === "extensions" ? "extensions" : "models")}
          onPatchSettings={({ effort, webMode }) => set({ ...(effort && { effort }), ...(webMode && { webMode: webMode === "on" ? "on" : "off" }) })}
          removeFile={(index) => onDraft((current) => ({ ...current, photos: current.photos.filter((_, at) => at !== index) }))}
          handleMicClick={nothing}
          runSlashCommand={() => onDraft((current) => ({ ...current, text: "" }))}
          setSlashIndex={nothing}
          setCaret={nothing}
          chipRanges={NO_FILES}
          onPaste={(event) => takePhotos(event, event.clipboardData.files)}
          onDrop={(event) => takePhotos(event, event.dataTransfer.files)}
          processFiles={addPhotos}
          setCompactLimit={() => false}
          clearAttachments={() => onDraft((current) => ({ ...current, photos: [] }))}
          stopReading={(file) => {
            file.takenOut.abort();
            setReading((before) => before.filter((one) => one !== file));
          }}
          workContext={workContext}
          remote={{ models: givenModels(models), force: (...asked) => void force(...asked), commandsOutside: state.commandsOutside, smart: state.smart }}
        />
      </ComposerQueueContext>
    </EnterSendsContext>
  );
}
