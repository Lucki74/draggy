import { useEffect, useLayoutEffect, useRef, useState, type ClipboardEvent, type KeyboardEvent } from "react";
import { allowedEfforts, EFFORT_ORDER, isThinking } from "../../ai/effort";
import type { AppMode } from "../../app/modes";
import { insertMention, mentionAt } from "../../chat/mentions";
import PermissionPicker from "../../chat/PermissionPicker";
import { baseName } from "../../files/tree";
import type { ForcedCapability } from "../../llama";
import Logo from "../../Logo";
import { ConfirmDialog } from "../../settings/Controls";
import { EFFORT_LABELS } from "../../settings/pages";
import type { DirectoryEntry, EffortLevel, PermissionMode } from "../../types";
import { Dialog, Icon, Menu } from "../../ui";
import { ModelList } from "./Catalog";
import type { Draft } from "./draft";
import { photoAttachment } from "./photo";
import { modelNamed, useRemoteTools } from "./remoteContext";
import { MOUSE, useMedia } from "./useScreen";

const MOST_PHOTOS = 10;
const MOST_HITS = 8;

export interface RemoteComposerProps {
  mode: AppMode;
  workspaceId: string;
  draft: Draft;
  running: boolean;
  queue: { id: string; content: string }[];
  /** Input over tools, as on a computer. On a phone the tools wait behind the plus. */
  wide: boolean;
  onDraft: (next: Draft | ((current: Draft) => Draft)) => void;
  onSend: () => void;
  onStop: () => void;
  onUnqueue: (itemId: string) => void;
}

/** A yes to turning on what the model was detected without, and the choice that waits for it. */
interface ForceRequest {
  model: string;
  capability: ForcedCapability;
  carryOn: () => void;
}

/** The effort as bars, one per level above off. */
function EffortBars({ level }: { level: EffortLevel }) {
  const lit = level === "auto" ? 0 : EFFORT_ORDER.indexOf(level);
  return (
    <span className="r-effort" aria-hidden="true">
      {EFFORT_ORDER.slice(1).map((name, index) => (
        <i key={name} data-lit={index < lit ? "" : undefined} />
      ))}
    </span>
  );
}

/** Files and folders of the project that go on with what was typed after the @. */
function useFileHits(workspaceId: string, query: string | null): DirectoryEntry[] {
  const { connection } = useRemoteTools();
  const cut = query === null ? -1 : query.lastIndexOf("/") + 1;
  const folder = query?.slice(0, Math.max(0, cut)) ?? "";
  const key = query === null ? null : `${workspaceId}:${folder}`;
  const [listed, setListed] = useState<{ key: string; entries: DirectoryEntry[] } | null>(null);

  useEffect(() => {
    if (key === null) return;
    let current = true;
    connection
      .call("files.list", { workspaceId, path: folder.replace(/\/$/, "") })
      .then((entries) => current && setListed({ key, entries }))
      // A folder that does not exist simply has nothing to offer.
      .catch(() => current && setListed({ key, entries: [] }));
    return () => {
      current = false;
    };
  }, [connection, workspaceId, folder, key]);

  if (query === null || listed?.key !== key) return [];
  const wanted = query.slice(cut).toLowerCase();
  return listed.entries.filter((entry) => entry.name.toLowerCase().includes(wanted)).slice(0, MOST_HITS);
}

export function RemoteComposer(props: RemoteComposerProps) {
  const { mode, workspaceId, draft, running, queue, wide, onDraft, onSend, onStop, onUnqueue } = props;
  const { connection, state, models, setModels, t, fail } = useRemoteTools();
  const [forceRequest, setForceRequest] = useState<ForceRequest | null>(null);
  const [toolsOpen, setToolsOpen] = useState(false);
  const [permissionOpen, setPermissionOpen] = useState(false);
  const [modelsOpen, setModelsOpen] = useState(false);
  const [caret, setCaret] = useState(0);
  const input = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const enterSends = useMedia(MOUSE);

  const choice = state.composer[mode];
  const model = modelNamed(models, choice.model);
  const efforts = allowedEfforts(mode, state.allowMaxInChat);
  const noTools = model ? !model.tools : false;
  const noThinking = model ? !model.thinking : false;
  // Without thinking the saved level does nothing, so the bars show none lit.
  const effort = noThinking ? "off" : choice.effort;
  const project = state.projects.find((candidate) => candidate.id === workspaceId);
  const mention = mode === "code" ? mentionAt(draft.text, caret) : null;
  const found = useFileHits(workspaceId, mention?.query ?? null);
  const query = mention?.query ?? null;
  const [place, setPlace] = useState<{ query: string | null; at: number; closed: boolean }>({ query, at: 0, closed: false });
  // Typing on starts again from the first file, and brings back a list closed with Escape.
  const { at: hitAt, closed: hitsClosed } = place.query === query ? place : { at: 0, closed: false };
  const hits = hitsClosed ? [] : found;
  const empty = !draft.text.trim() && !draft.photos.length;

  useLayoutEffect(() => {
    const field = input.current;
    if (!field) return;
    field.style.height = "auto";
    field.style.height = `${field.scrollHeight}px`;
  }, [draft.text, wide]);

  const set = (change: { effort?: EffortLevel; webMode?: "on" | "off" }) => {
    connection.call("composer.set", { mode, ...change }).catch(fail);
  };
  const setPermission = (next: PermissionMode) => {
    connection.call("projects.permission", { workspaceId, mode: next }).catch(fail);
  };

  const force = async (ref: string, capability: ForcedCapability, on: boolean, carryOn?: () => void) => {
    try {
      setModels(await connection.call("models.force", { model: ref, capability, on }));
      carryOn?.();
    } catch (error) {
      fail(error);
    }
  };
  const askToForce = (capability: ForcedCapability, carryOn: () => void) => setForceRequest({ model: choice.model, capability, carryOn });

  const photoCount = useRef(0);
  useLayoutEffect(() => {
    photoCount.current = draft.photos.length;
  }, [draft.photos]);

  const addPhotos = async (files: File[]) => {
    const results = await Promise.allSettled(files.slice(0, MOST_PHOTOS - draft.photos.length).map(photoAttachment));
    const photos = results.flatMap((result) => (result.status === "fulfilled" ? [result.value] : []));
    const unreadable = results.length - photos.length;
    // Reading a photo takes a moment, and what was typed or added meanwhile stays.
    const tooMany = photoCount.current + files.length - unreadable > MOST_PHOTOS;
    onDraft((current) => ({ ...current, photos: [...current.photos, ...photos].slice(0, MOST_PHOTOS) }));
    if (tooMany) fail(new Error(t("remotePhotoLimit").replace("{count}", String(MOST_PHOTOS))));
    else if (unreadable) fail(new Error(t("unreadableImage")));
  };

  const pickHit = (entry: DirectoryEntry) => {
    if (!mention) return;
    const folder = mention.query.slice(0, mention.query.lastIndexOf("/") + 1);
    const path = `${folder}${entry.name}`;
    // A folder stays open for the next step, so its own mention is not finished yet.
    const next = entry.isDirectory
      ? { text: `${draft.text.slice(0, mention.start)}@${path}/${draft.text.slice(caret)}`, caret: mention.start + path.length + 2 }
      : insertMention(draft.text, mention, caret, path);
    onDraft({ ...draft, text: next.text });
    setCaret(next.caret);
    requestAnimationFrame(() => {
      input.current?.focus();
      input.current?.setSelectionRange(next.caret, next.caret);
    });
  };

  const send = () => {
    if (empty) return;
    setToolsOpen(false);
    onSend();
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (hits.length && event.key === "Escape") return setPlace({ query, at: 0, closed: true });
    if (hits.length && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
      event.preventDefault();
      return setPlace({ query, at: (hitAt + (event.key === "ArrowDown" ? 1 : -1) + hits.length) % hits.length, closed: false });
    }
    if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
    if (hits.length) {
      event.preventDefault();
      pickHit(hits[Math.min(hitAt, hits.length - 1)]);
    } else if (enterSends) {
      event.preventDefault();
      send();
    }
  };

  const onPaste = (event: ClipboardEvent) => {
    const images = [...event.clipboardData.files].filter((file) => file.type.startsWith("image/"));
    if (!images.length) return;
    event.preventDefault();
    void addPhotos(images);
  };

  const field = (
    <textarea
      ref={input}
      rows={1}
      value={draft.text}
      placeholder={mode === "code" ? t("remoteAskMention") : t("remoteAskAnything")}
      aria-label={t("composerReply")}
      aria-controls={hits.length ? "r-hits" : undefined}
      aria-activedescendant={hits.length ? `r-hit-${hitAt}` : undefined}
      enterKeyHint={enterSends ? "send" : "enter"}
      onChange={(event) => {
        onDraft({ ...draft, text: event.target.value });
        setCaret(event.target.selectionStart);
      }}
      onSelect={(event) => setCaret(event.currentTarget.selectionStart)}
      onKeyDown={onKeyDown}
      onPaste={onPaste}
    />
  );

  const stops = running && empty;
  const sendButton = (
    <button
      type="button"
      className="r-send"
      data-stop={stops ? "" : undefined}
      aria-label={stops ? t("stopGenerating") : t("send")}
      disabled={!stops && empty}
      onClick={stops ? onStop : send}
    >
      <Icon name={stops ? "stop" : "arrow-up"} size={22} filled={stops} />
    </button>
  );

  const tools = (
    <>
      <button type="button" className="r-ib" aria-label={t("remoteAddPhoto")} disabled={draft.photos.length >= MOST_PHOTOS} onClick={() => picker.current?.click()}>
        <Icon name="image" size={22} />
      </button>
      <button
        type="button"
        className="r-ib"
        aria-label={t("webSearchPage")}
        aria-pressed={choice.webMode === "on" && !noTools}
        data-unavailable={noTools ? "" : undefined}
        onClick={() => {
          if (noTools) askToForce("tools", () => set({ webMode: "on" }));
          else set({ webMode: choice.webMode === "on" ? "off" : "on" });
        }}
      >
        <Icon name="globe-simple" size={22} />
      </button>
      {project && (
        <span className="r-permission">
          <PermissionPicker
            mode={project.permissionMode}
            open={permissionOpen}
            onOpenChange={setPermissionOpen}
            onPick={setPermission}
            toolsUnavailable={noTools}
            onEnableTools={(carryOn) => askToForce("tools", carryOn)}
            commandsOutside={state.commandsOutside}
            smartThere={state.smart}
            t={t}
          />
        </span>
      )}
      <Menu
        label={t("effort")}
        side="top"
        align="start"
        fitWindow
        items={efforts.map((level) => ({
          id: level,
          label: t(EFFORT_LABELS[level]),
          checked: level === effort,
          onSelect: () => {
            if (noThinking && level !== "auto" && isThinking(level)) askToForce("thinking", () => set({ effort: level }));
            else set({ effort: level });
          },
        }))}
        trigger={(trigger) => (
          <button
            type="button"
            {...trigger}
            className="r-ib"
            data-unavailable={noThinking ? "" : undefined}
            aria-label={`${t("effort")}: ${t(EFFORT_LABELS[effort])}`}
            aria-pressed={effort !== "auto" && isThinking(effort)}
          >
            <EffortBars level={effort} />
          </button>
        )}
      />
      {model && model.forced.length > 0 && (
        <Menu
          label={t("more")}
          side="top"
          align="start"
          fitWindow
          items={model.forced.map((capability) => ({
            id: capability,
            label: t(capability === "tools" ? "toolsForcedOn" : "thinkingForcedOn"),
            checked: true,
            toggle: true,
            onSelect: () => void force(model.ref, capability, false),
          }))}
          trigger={(trigger) => (
            <button type="button" {...trigger} className="r-ib" aria-label={model.forced.map((one) => t(one === "tools" ? "toolsForcedOn" : "thinkingForcedOn")).join(", ")}>
              <Icon name="warning" size={22} />
            </button>
          )}
        />
      )}
      <button type="button" className="r-model" aria-haspopup="dialog" onClick={() => setModelsOpen(true)}>
        <Logo className="r-dragon-small" />
        <span>{model?.name ?? (choice.model ? baseName(choice.model) : t("noModelSelected"))}</span>
      </button>
    </>
  );

  return (
    <div className="r-composer-wrap">
      {queue.length > 0 && (
        <ul className="r-queue" aria-label={t("queuedMessages")}>
          {queue.map((item) => (
            <li key={item.id}>
              <span>{item.content}</span>
              <button type="button" className="r-ib" aria-label={t("remove")} onClick={() => onUnqueue(item.id)}>
                <Icon name="x" size={18} />
              </button>
            </li>
          ))}
        </ul>
      )}
      {hits.length > 0 && (
        <div id="r-hits" className="r-hits" role="listbox" aria-label={t("projectFiles")}>
          {hits.map((entry, at) => (
            <button key={entry.name} id={`r-hit-${at}`} type="button" role="option" aria-selected={at === hitAt} tabIndex={-1} className="r-row" onClick={() => pickHit(entry)}>
              <Icon name={entry.isDirectory ? "folder-open" : "file"} size={18} />
              <span className="r-t">{entry.name}</span>
            </button>
          ))}
        </div>
      )}
      <div className="r-composer" data-wide={wide ? "" : undefined}>
        {draft.photos.length > 0 && (
          <div className="r-photos">
            {draft.photos.map((photo, index) => (
              <span key={index}>
                <img src={photo.content} alt={photo.name} />
                <button
                  type="button"
                  aria-label={`${t("remove")}: ${photo.name}`}
                  onClick={() => onDraft({ ...draft, photos: draft.photos.filter((_, at) => at !== index) })}
                >
                  <Icon name="x" size={14} />
                </button>
              </span>
            ))}
          </div>
        )}
        {wide ? (
          <>
            {field}
            <div className="r-tools">
              {tools}
              {sendButton}
            </div>
          </>
        ) : (
          <>
            {toolsOpen && <div className="r-tools">{tools}</div>}
            <div className="r-line">
              <button type="button" className="r-ib" aria-label={t("more")} aria-expanded={toolsOpen} onClick={() => setToolsOpen(!toolsOpen)}>
                <Icon name={toolsOpen ? "x" : "plus"} size={22} />
              </button>
              {field}
              {sendButton}
            </div>
          </>
        )}
      </div>
      <input
        ref={picker}
        type="file"
        accept="image/*"
        multiple
        hidden
        onChange={(event) => {
          const files = [...(event.target.files ?? [])];
          event.target.value = "";
          void addPhotos(files);
        }}
      />
      <Dialog open={modelsOpen} onClose={() => setModelsOpen(false)} title={t("model")} closeLabel={t("closeDialog")}>
        <div className="r-model-dialog">
          <ModelList mode={mode} onPicked={() => setModelsOpen(false)} />
        </div>
      </Dialog>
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
            void force(forceRequest.model, forceRequest.capability, true, forceRequest.carryOn);
          }}
        />
      )}
    </div>
  );
}
