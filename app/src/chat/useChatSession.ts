import { useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import {
    ACCEPTED_EXTENSIONS,
    DOCUMENT_EXTENSIONS,
    IMAGE_EXTENSIONS,
    MAC_ONLY_EXTENSIONS,
    MAX_SOUND_BYTES,
    MAX_SOUND_SECONDS,
    MAX_TEXT_FILE_BYTES,
    SOUND_EXTENSIONS,
    VIDEO_EXTENSIONS,
    extensionOf,
    looksLikeImage,
    MAX_PASTED_VIDEO_BYTES,
    planAttachment,
    type AttachmentPlan,
    type FileFacts,
} from "./attachments";
import { formatVideoRef, videoErrorKey, videoRefOf } from "./videoRef";
import { refusalText } from "./attachmentRefusal";
import { startVideoIndex } from "./videoStatus";
import { soundAttachment, soundRefOf } from "./soundRef";
import { soundLength } from "./soundLength";
import { followSound, stopWords } from "./soundWords";
import { sendablePicture } from "./sendablePicture";
import {
    displayModelName,
    foldWindow,
    getModelInfo,
    knownCapability,
    needsTextModeTools,
    onModelInfoChange,
    windowCeiling,
} from "../llama";
import type { ContextMeasurement } from "../agent/agentLoop";
import {
    MIN_COMPACT_LIMIT,
    contextDetails,
    describeContextWindow,
    formatTokenCount,
    measureBreakdown,
    parseTokenCount,
} from "../agent/contextBreakdown";
import type { ContextBreakdown } from "../agent/contextBreakdown";
import { useLiveTurn } from "../agent/liveTurn";
import { ratioFor } from "../agent/contextFit";
import { loadedSkillIds } from "../skills/skills";
import { expandCustomCommand } from "./customCommands";
import { useCustomCommands } from "./customCommandStore";
import { useProviderOf } from "../providers/useProviders";
import { isSpeechSupported, startRecording, transcribe } from "../speech";
import type { Recorder } from "../speech";
import type { ModelInfo } from "../llama";
import type { CompactOutcome } from "../agent/taskManager";
import type { OpenSettings } from "../settings/pages";
import {
    clampSlashIndex,
    matchSlashCommands,
    commandRanges,
    replaceSlashToken,
    withoutSlashToken,
    slashTokenAt,
    usableCommands,
} from "./slashCommands";
import { onMac } from "../ui/shortcuts";
import { decodeText, isBinary } from "../utils";
import {
    draftForgotten,
    draftKeyFor,
    draftKeyOfChat,
    readDraft,
    updateDraft,
    useDraft,
    type Draft,
    type FileBeingRead,
} from "./composerDrafts";
import { blanksOf, insertPrompt } from "./savedPrompts";
import type { SavedPrompt } from "../types";
import { appendMention, FILL_EVENT, MENTION_EVENT, RESTORE_EVENT } from "./mentions";
import type {
    AppSettings,
    Attachment,
    ChatSession,
    InstalledSkill,
    VideoRef,
} from "../types";
import { logRendererError, logRendererEvent, swallowed } from "../logger";
import { useUnfinished } from "../reload/unfinished";

const MEASURE_DELAY_MS = 400;

type VideoApi = NonNullable<Window["draggy"]>["video"];
type PickedFile = Extract<Awaited<ReturnType<VideoApi["pick"]>>, { success: true }>["files"][number];

/** What reading one file gave: the attachment, why it was refused, or both an attachment and a note about it. */
interface FileRead {
    file?: Attachment;
    remark?: string;
    /** The sound itself, whose words are still to be written down. */
    recording?: File;
}

export type MicState = "idle" | "starting" | "recording" | "loading" | "transcribing";

export interface UseChatSessionOptions {
    model: string;
    chat: ChatSession;
    surface: "chat" | "code";
    settings: AppSettings;
    skills: InstalledSkill[];
    seedDraft?: string;
    onSeedUsed?: () => void;
    onNewChat: () => void;
    onOpenSettings: OpenSettings;
    onPatchSettings: (patch: Partial<AppSettings>) => void;
    onMeasureContext?: (
        draft: string,
        attachments: Attachment[],
        options: { signal: AbortSignal; allowLoad: boolean },
    ) => Promise<ContextMeasurement | null>;
    onCompact?: () => Promise<CompactOutcome>;
    onProjectMemory?: () => void;
    onInitProject?: () => void;
    t: (key: string) => string;
}

/* State coordinator for the draft, model telemetry, slash actions and mic input. */
export function useChatSession({
    model,
    chat,
    surface,
    settings,
    skills,
    seedDraft,
    onSeedUsed,
    onNewChat,
    onOpenSettings,
    onPatchSettings,
    onMeasureContext,
    onCompact,
    onProjectMemory,
    onInitProject,
    t,
}: UseChatSessionOptions) {
    const draftKey = draftKeyFor(chat, surface);
    const {
        text: input,
        files: attachedFiles,
        reading,
        remarks,
        refused: refusedFiles,
        setText: setInput,
        setFiles: setAttachedFiles,
        setRefused,
    } = useDraft(chat.id, draftKey);

    useEffect(() => {
        if (!seedDraft) return;
        setInput(seedDraft);
        onSeedUsed?.();
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    useEffect(() => {
        const add = (event: Event) => {
            const path = (event as CustomEvent<string>).detail;
            if (typeof path === "string" && path) setInput((text) => appendMention(text, path));
        };
        window.addEventListener(MENTION_EVENT, add);
        return () => window.removeEventListener(MENTION_EVENT, add);
    }, [setInput]);

    useEffect(() => {
        const fill = (event: Event) => {
            const text = (event as CustomEvent<string>).detail;
            if (typeof text === "string") setInput(text);
        };
        window.addEventListener(FILL_EVENT, fill);
        return () => window.removeEventListener(FILL_EVENT, fill);
    }, [setInput]);

    useEffect(() => {
        const restore = (event: Event) => {
            const text = (event as CustomEvent<string>).detail;
            if (typeof text === "string") setInput((draft) => (draft.trim() ? `${text}\n${draft}` : text));
        };
        window.addEventListener(RESTORE_EVENT, restore);
        return () => window.removeEventListener(RESTORE_EVENT, restore);
    }, [setInput]);

    const [fileErrors, setFileErrors] = useState<string[]>([]);
    const [notice, setNotice] = useState<string | null>(null);
    const [micState, setMicState] = useState<MicState>("idle");
    useUnfinished("dictation", micState !== "idle");
    const [micDetail, setMicDetail] = useState("");
    const [micAnalyser, setMicAnalyser] = useState<AnalyserNode | null>(null);
    const [slashIndex, setSlashIndex] = useState(0);
    // Where the caret is in the field, so a /command typed mid-message opens the menu too.
    const [caret, setCaret] = useState<number | null>(null);
    const [lastSlashQuery, setLastSlashQuery] = useState<string | null>(null);
    const recorderRef = useRef<Recorder | null>(null);
    /** Set while the microphone opens or its words are written down. State lags behind two quick clicks. */
    const micBusy = useRef(false);
    /** The chat the recording was started in, which its words go to. */
    const recordingChat = useRef(chat.id);

    const [probedModel, setProbedModel] = useState<{ model: string; info: ModelInfo | null }>({
        model,
        info: null,
    });
    const modelProvider = useProviderOf(model);
    const tellToolsRefused = useEffectEvent(() => setFileErrors([t("toolsRefused").replace("{model}", displayModelName(model))]));

    useEffect(() => {
        let cancelled = false;
        let timer: ReturnType<typeof setTimeout>;
        /** The refusal known so far; undefined until the model is, so an old one is not told as news. */
        let refusedAt: number | null | undefined;

        const probe = (attempt: number) => {
            getModelInfo(model).then((info) => {
                if (cancelled) return;
                if (info) {
                    setProbedModel({ model, info });
                    const latest = info.toolsRefusedAt ?? null;
                    if (latest !== null && refusedAt !== undefined && latest !== refusedAt) tellToolsRefused();
                    refusedAt = latest;
                } else if (attempt < 5) timer = setTimeout(() => probe(attempt + 1), 3000);
            });
        };
        probe(0);

        const stopListening = onModelInfoChange(() => probe(0));
        return () => {
            cancelled = true;
            clearTimeout(timer);
            stopListening();
        };
    }, [model]);

    const modelInfo = probedModel.model === model ? probedModel.info : null;
    const thinkingUnavailable = modelInfo !== null && knownCapability(modelInfo, "thinking") === false;
    const toolsUnavailable = needsTextModeTools(modelInfo);

    const gone = useRef(false);
    useEffect(() => {
        gone.current = false;
        return () => {
            gone.current = true;
            recorderRef.current?.cancel();
        };
    }, []);

    const openChat = useRef(chat.id);
    useEffect(() => {
        openChat.current = chat.id;
    }, [chat.id]);

    /** Puts a result that took a while into the draft it was started for, whichever chat is open by now. */
    const deliver = (chatId: string, change: Parameters<typeof updateDraft>[1]) => {
        if (draftForgotten(chatId)) return;
        const key = draftKeyOfChat(chatId);
        updateDraft(key, change);
        if (key !== draftKeyOfChat(openChat.current)) setNotice(t("addedToEarlierChat"));
    };

    /** Turns the recording into text for its draft, after a click or because the microphone was unplugged. */
    const finishRecording = async (isLost: boolean) => {
        const recorder = recorderRef.current;
        recorderRef.current = null;
        if (!recorder) {
            setMicState("idle");
            return;
        }

        micBusy.current = true;
        setMicAnalyser(null);
        setMicState("transcribing");
        setMicDetail("");
        if (isLost) setFileErrors([t("micLost")]);
        try {
            const audio = await recorder.stop();
            const text = await transcribe(audio, {
                language: settings.language,
                onProgress: (progress) => {
                    setMicState("loading");
                    setMicDetail(`${Math.round(progress.percent)}%`);
                },
            });
            if (text) {
                deliver(recordingChat.current, ({ text: before }) => ({ text: before.trim() ? `${before.trim()} ${text}` : text }));
            }
        } catch (err) {
            logRendererError("chat", "voice transcription failed", err);
            if (!isLost) setFileErrors([err instanceof Error ? err.message : t("micUnavailable")]);
        } finally {
            micBusy.current = false;
            setMicState("idle");
            setMicDetail("");
        }
    };

    const handleMicClick = async () => {
        if (micBusy.current) return;
        if (micState === "recording") return finishRecording(false);

        recordingChat.current = chat.id;
        // Opening the microphone takes a moment, and a second click meanwhile must not open another.
        micBusy.current = true;
        setMicState("starting");
        try {
            const recorder = await startRecording(() => void finishRecording(true));
            if (gone.current) {
                recorder.cancel();
                return;
            }
            recorderRef.current = recorder;
            setMicAnalyser(recorder.analyser);
            setMicState("recording");
        } catch (error) {
            logRendererError("chat", "microphone start failed", error);
            setFileErrors([t("micUnavailable")]);
            setMicState("idle");
        } finally {
            micBusy.current = false;
        }
    };

    const runCompact = async () => {
        if (!onCompact) return;
        const outcome = await onCompact();
        if (outcome === "nothing") setNotice(t("nothingToCompact"));
        else if (outcome === "busy") setNotice(t("compactWhileBusy"));
        else if (outcome === "failed") setFileErrors([t("compactFailed")]);
    };

    const addFile = (file: Attachment, at: number) =>
        setAttachedFiles((files) => [...files.slice(0, at), file, ...files.slice(at)]);

    const clearAttachments = () => {
        for (const file of attachedFiles) stopWords(soundRefOf(file)?.hash);
        setAttachedFiles([]);
        setRefused([]);
        setFileErrors([]);
    };

    const dismissRefused = (message: string) => setRefused((lines) => lines.filter((line) => line !== message));

    const setCompactLimit = (argument: string) => {
        const limit = parseTokenCount(argument);
        if (limit === undefined || (limit !== null && limit < MIN_COMPACT_LIMIT)) {
            setFileErrors([t("compactLimitInvalid")]);
            return false;
        }

        onPatchSettings({ compactLimit: limit });
        setNotice(
            limit === null
                ? t("compactLimitCleared")
                : t("compactLimitSet").replace("{count}", formatTokenCount(limit)),
        );
        return true;
    };

    // Filtered once: a custom file named like a built-in or a skill is neither listed nor expanded.
    const customCommands = usableCommands(useCustomCommands(), skills);

    const [filling, setFilling] = useState<SavedPrompt | null>(null);

    const placePrompt = (body: string): number => {
        const token = slashTokenAt(input, Math.min(caret ?? input.length, input.length));
        const next = insertPrompt(input, token, body);
        setInput(next.text);
        setCaret(next.caret);
        setFilling(null);
        return next.caret;
    };

    const runSlashCommand = (id: string): number | void => {
        const prompt = slashMatches.some((command) => command.id === id && command.badge === "prompt")
            ? settings.savedPrompts.find((one) => one.name === id)
            : undefined;
        if (prompt) return blanksOf(prompt.body).length > 0 ? setFilling(prompt) : placePrompt(prompt.body);

        const token = slashTokenAt(input, Math.min(caret ?? input.length, input.length));
        if (id === "compact-limit" || id === "image" || skills.some((skill) => skill.id === id) || customCommands.some((command) => command.id === id)) {
            if (!token) {
                setInput(`/${id} `);
                return;
            }
            const next = replaceSlashToken(input, token, id);
            setInput(next.text);
            setCaret(next.caret);
            return next.caret;
        }

        setInput(token ? withoutSlashToken(input, token) : "");
        if (id === "new") onNewChat();
        else if (id === "compact") void runCompact();
        else if (id === "settings") onOpenSettings(surface);
        else if (id === "voice") void handleMicClick();
        else if (id === "memory") onProjectMemory?.();
        else if (id === "init") onInitProject?.();
        else if (id === "prompts") onOpenSettings("general");
    };

    useEffect(() => {
        if (fileErrors.length === 0) return;
        const handle = setTimeout(() => setFileErrors([]), 6000);
        return () => clearTimeout(handle);
    }, [fileErrors]);

    useEffect(() => {
        if (!notice) return;
        const handle = setTimeout(() => setNotice(null), 4000);
        return () => clearTimeout(handle);
    }, [notice]);

    const removeFile = (index: number) => {
        setAttachedFiles((prev) => {
            const removed = prev[index] ? videoRefOf(prev[index]) : null;
            const rest = prev.filter((_, i) => i !== index);
            const sound = prev[index] && soundRefOf(prev[index])?.hash;
            if (sound && !rest.some((file) => soundRefOf(file)?.hash === sound)) stopWords(sound);
            // An index nobody waits for any more is stopped; a tool restarts it if an older turn asks.
            if (removed && !rest.some((file) => videoRefOf(file)?.hash === removed.hash)) {
                window.draggy?.video
                    .cancel(removed.hash)
                    .catch(swallowed("video.cancel", "the index finishes unused"));
            }
            return rest;
        });
    };

    const visionSupported = modelInfo === null || modelInfo.capabilities.includes("vision");
    const documentsSupported = Boolean(window.draggy);

    const acceptedExtensions = ACCEPTED_EXTENSIONS.filter(
        (extension) =>
            documentsSupported ||
            ![DOCUMENT_EXTENSIONS, VIDEO_EXTENSIONS, SOUND_EXTENSIONS].some((needBackend) => needBackend.includes(extension)),
    ).concat(IMAGE_EXTENSIONS.filter((extension) => onMac() || !MAC_ONLY_EXTENSIONS.includes(extension)));
    const acceptAttribute = acceptedExtensions.map((extension) => "." + extension).join(",");

    /** A refusal from the video channels in the user's language where a key fits, else the backend's words. */
    const videoRefusal = (file: FileFacts, reply: { code?: string; error: string }) => {
        const key = videoErrorKey(reply.code);
        logRendererEvent("chat", "WARN", "video refused", { code: reply.code, reason: reply.error });
        return key || !reply.error ? refusalText(file, key ?? "unsupportedFile", { visionSupported }, t) : `${file.name} - ${reply.error}`;
    };

    /** The attachment for an imported video. A text-only model still gets its handle line, so the user is told it will not see frames. */
    const videoRead = (type: string, imported: { hash: string; name: string; meta: VideoRef["meta"] }): FileRead => ({
        file: {
            name: imported.name,
            type: type.startsWith("video/") ? type : "video/mp4",
            content: formatVideoRef({ kind: "video", hash: imported.hash, name: imported.name, meta: imported.meta }),
        },
        remark: visionSupported ? undefined : t("videoNoVisionNote"),
    });

    /** Stores a recording. */
    const readSound = async (file: File): Promise<FileRead> => {
        const refused = (reason: string) => ({ remark: `${file.name} - ${t(reason)}` });
        const api = window.draggy?.video;
        if (!api) return refused("unsupportedFile");
        if (file.size > MAX_SOUND_BYTES) return refused("fileTooLarge");
        const length = await soundLength(file);
        if (!length.playable) return refused("unreadableSound");
        if ((length.seconds ?? 0) > MAX_SOUND_SECONDS) return refused("soundTooLong");
        const stored = await api.importSound(file.name, new Uint8Array(await file.arrayBuffer()));
        if (!stored.success) return refused("unsupportedFile");
        const type = file.type.startsWith("audio/") ? file.type : "audio/mp4";
        return {
            file: soundAttachment(type, { kind: "sound", hash: stored.hash, name: file.name, duration_s: length.seconds }),
            recording: file,
        };
    };

    /** Puts the words into the draft once they are written down, whichever chat is open by then. */
    const followWords = (chatId: string, hash: string, recording: File) =>
        followSound(hash, recording, ({ words, seconds }) =>
            updateDraft(draftKeyOfChat(chatId), ({ files }) => ({
                files: files.map((file) => {
                    const sound = soundRefOf(file);
                    return sound?.hash === hash ? soundAttachment(file.type, { ...sound, words, duration_s: sound.duration_s ?? seconds }) : file;
                }),
            })),
        );

    /** Why a file is turned down before anything is read. A temporary chat copies no video or sound to disk. */
    const refusalBefore = (facts: FileFacts, plan: AttachmentPlan): FileRead | null => {
        if (plan.kind === "reject") return { remark: refusalText(facts, plan.reason, { visionSupported }, t) };
        const isCopied = plan.kind === "video" || plan.kind === "sound";
        return isCopied && chat.temporary ? { remark: `${facts.name} - ${t("temporaryNoMedia")}` } : null;
    };

    const readFile = async (file: File): Promise<FileRead> => {
        const unsupported = { remark: `${file.name} - ${t("unsupportedFile")}` };
        const plan = planAttachment(file, { visionSupported });
        const refusal = refusalBefore(file, plan);
        if (refusal) return refusal;

        if (plan.kind === "video") {
            const api = window.draggy?.video;
            if (!api) return unsupported;
            // A browser File has no path, so its bytes cross IPC; large ones go through the picker.
            if (file.size > MAX_PASTED_VIDEO_BYTES) return { remark: `${file.name} - ${t("videoTooLargeToPaste")}` };
            const imported = await api.importBytes(file.name, new Uint8Array(await file.arrayBuffer()));
            if (imported.success) return videoRead(file.type, imported);
            // Phones also put a recording without a picture into .3gp, .mp4 and .mov files.
            return imported.code === "E_NO_VIDEO_STREAM" ? readSound(file) : { remark: videoRefusal(file, imported) };
        }

        if (plan.kind === "sound") return readSound(file);

        if (plan.kind === "image") {
            const picture = await sendablePicture(file);
            return picture ? { file: picture } : { remark: refusalText(file, "unreadableImage", { visionSupported }, t) };
        }

        if (plan.kind === "document") {
            const bytes = new Uint8Array(await file.arrayBuffer());
            const parsed = await window.draggy?.readDocument(file.name, bytes);
            if (!parsed?.success || !parsed.text) return { remark: `${file.name} - ${parsed?.error || t("unsupportedFile")}` };
            return {
                file: { name: file.name, type: file.type || "application/octet-stream", content: parsed.text },
                remark: parsed.truncated ? `${file.name} - ${t("documentCut")}` : undefined,
            };
        }

        const tooLarge = file.size > MAX_TEXT_FILE_BYTES;
        const read = tooLarge ? file.slice(0, 4096) : file;
        const content = decodeText(new Uint8Array(await read.arrayBuffer()));
        // The start of a large file may end inside a letter, which reads as up to three marks.
        if (isBinary(tooLarge ? content.slice(0, -3) : content)) return unsupported;
        if (tooLarge) return { remark: refusalText(file, "fileTooLarge", { visionSupported }, t) };
        return { file: { name: file.name, type: file.type || "text/plain", content } };
    };

    /** Shows each file as being read from the start, then swaps it for its attachment. One taken out meanwhile is let go. */
    const readInto = async (chatId: string, files: { facts: FileFacts; read: () => Promise<FileRead> }[]) => {
        if (draftForgotten(chatId)) return;
        setFileErrors([]);
        // A file that is taken stands in for the ones refused before it, so their lines go.
        const settled = new Set(readDraft(draftKeyOfChat(chatId)).refused);
        const queue = files.map(({ facts, read }) => {
            const isMedia = ["image", "video", "sound"].includes(planAttachment(facts, { visionSupported }).kind);
            return { facts, read, entry: { name: facts.name, isMedia, takenOut: new AbortController() } };
        });
        updateDraft(draftKeyOfChat(chatId), ({ reading }) => ({ reading: [...reading, ...queue.map(({ entry }) => entry)] }));

        for (const { facts, read, entry } of queue) {
            const { signal } = entry.takenOut;
            if (signal.aborted) continue;
            const takenOut = new Promise<null>((resolve) => signal.addEventListener("abort", () => resolve(null), { once: true }));
            const result = await Promise.race([takenOut, read()]).catch((error: unknown): FileRead => {
                logRendererError("chat", "attachment read failed", error, { size: facts.size });
                return { remark: `${facts.name} - ${t("unsupportedFile")}` };
            });
            if (!result || signal.aborted) continue;

            const { file, remark, recording } = result;
            // Indexing starts now, so it is likely done when a tool asks.
            const video = file && videoRefOf(file);
            if (video) void startVideoIndex(video.hash);
            // Before the file is in, so that a message waiting for it waits for its words as well.
            const sound = file && soundRefOf(file);
            if (sound && recording) followWords(chatId, sound.hash, recording);
            const refusal = file ? undefined : remark;
            if (refusal) settled.delete(refusal);
            const change = (draft: Draft) => ({
                reading: draft.reading.filter((other) => other !== entry),
                files: file ? [...draft.files, file] : draft.files,
                remarks: draft.remarks + (remark ? 1 : 0),
                refused: refusal ? [...new Set([...draft.refused, refusal])] : draft.refused.filter((line) => !settled.has(line)),
            });
            if (file) deliver(chatId, change);
            else updateDraft(draftKeyOfChat(chatId), change);
            // Another batch may be read meanwhile, and its notes are still to be read too.
            if (file && remark) setFileErrors((shown) => [...new Set([...shown, remark])]);
        }
    };

    const processFiles = (files: File[]) => readInto(chat.id, files.map((file) => ({ facts: file, read: () => readFile(file) })));

    const stopReading = (entry: FileBeingRead) => {
        entry.takenOut.abort();
        updateDraft(draftKey, (draft) => ({ reading: draft.reading.filter((other) => other !== entry) }));
    };

    /** The native picker hands over paths, so a video of any size is copied by the backend, never read here.
     * Every other file is read and takes the same path as a dropped one. */
    const readPicked = async (api: VideoApi, { path, name }: PickedFile, facts: FileFacts): Promise<FileRead> => {
        const plan = planAttachment(facts, { visionSupported });
        const refusal = refusalBefore(facts, plan);
        if (refusal) return refusal;
        if (plan.kind === "video") {
            const imported = await api.import(path, name);
            if (imported.success) return videoRead("", imported);
            if (imported.code !== "E_NO_VIDEO_STREAM") return { remark: videoRefusal(facts, imported) };
        }
        const read = await api.readPicked(path);
        if (!read.success) return { remark: `${name} - ${t("unsupportedFile")}` };
        const type = looksLikeImage(facts) ? `image/${extensionOf(name)}` : "";
        return readFile(new File([Uint8Array.from(atob(read.data), (char) => char.charCodeAt(0))], name, { type }));
    };

    const pickFiles = async () => {
        const api = window.draggy?.video;
        if (!api) return;
        const picked = await api.pick().catch((error: unknown) => {
            logRendererError("chat", "file picker failed", error);
            return { success: false as const, cancelled: false };
        });
        if (!picked.success) {
            if (!picked.cancelled) setFileErrors([t("filePickerFailed")]);
            return;
        }
        await readInto(
            chat.id,
            picked.files.map((entry) => {
                const facts = { name: entry.name, size: entry.size, type: "" };
                return { facts, read: () => readPicked(api, entry, facts) };
            }),
        );
    };

    const chipRanges = useMemo(() => commandRanges(input, { surface, skills }), [input, surface, skills]);
    const slashQuery = slashTokenAt(input, Math.min(caret ?? input.length, input.length))?.query ?? null;
    const matched = matchSlashCommands(input, { surface, skills, custom: customCommands, prompts: settings.savedPrompts, caret: caret ?? undefined });
    const slashMatches = chat.temporary ? matched.filter((command) => command.id !== "image" && command.id !== "files") : matched;

    if (lastSlashQuery !== slashQuery) {
        setLastSlashQuery(slashQuery);
        setSlashIndex(0);
    }
    const activeSlashIndex = clampSlashIndex(slashIndex, slashMatches.length);

    const lastMetrics = useMemo(() => {
        for (let i = chat.messages.length - 1; i >= 0; i--) {
            const message = chat.messages[i];
            if (message.role !== "assistant") continue;

            const versionIndex = message.currentVersionIndex;
            const active =
                message.versions && versionIndex !== undefined && versionIndex < message.versions.length
                    ? message.versions[versionIndex]
                    : message;

            if (active.metrics) return active.metrics;
        }
        return null;
    }, [chat.messages]);

    const compacting = chat.messages.some((message) => message.fold?.status === "running");
    const live = useLiveTurn(chat.id);
    const drafting = input.trim().length > 0 || attachedFiles.length > 0;
    const lastMessage = chat.messages[chat.messages.length - 1];

    const historyKey = [
        model,
        chat.id,
        chat.messages.length,
        lastMessage?.id ?? "",
        lastMessage?.content.length ?? 0,
        settings.effort,
        settings.webMode,
        chat.compaction?.throughIndex ?? -1,
    ].join("|");
    const measureKey = `${historyKey}|${input}|${attachedFiles.map((file) => `${file.name}:${file.content.length}`).join(",")}`;

    const [measured, setMeasured] = useState<{
        key: string;
        historyKey: string;
        drafted: boolean;
        value: ContextMeasurement;
    } | null>(null);
    const [undrafted, setUndrafted] = useState<{ historyKey: string; tokens: number } | null>(null);

    useEffect(() => {
        if (!onMeasureContext || chat.isGenerating || chat.unloaded) return;

        const controller = new AbortController();
        const timer = setTimeout(
            () => {
                onMeasureContext(input, attachedFiles, { signal: controller.signal, allowLoad: false })
                    .then((value) => {
                        if (!value || controller.signal.aborted) return;
                        setMeasured({ key: measureKey, historyKey, drafted: drafting, value });
                        if (!drafting) setUndrafted({ historyKey, tokens: value.tokens });
                    })
                    .catch(swallowed("chat", "best effort, the screen works without it"));
            },
            drafting ? MEASURE_DELAY_MS : 0,
        );

        return () => {
            clearTimeout(timer);
            controller.abort();
        };
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [measureKey, chat.isGenerating, onMeasureContext]);

    const current = measured?.key === measureKey ? measured : null;
    const lastTotal = lastMetrics
        ? (lastMetrics.contextTokens ?? lastMetrics.promptTokens + lastMetrics.responseTokens)
        : null;

    let usedTokens: number | null = null;
    let exactFigure = true;
    let loadedTokens = lastMetrics?.contextWindow ?? null;
    let draftTokens = 0;

    if (chat.isGenerating && live) {
        usedTokens = live.contextTokens;
        exactFigure = live.contextExact;
        loadedTokens = live.contextWindow;
    } else if (chat.isGenerating && measured?.drafted) {
        usedTokens = measured.value.tokens;
        loadedTokens = measured.value.window;
    } else if (current) {
        usedTokens = current.value.tokens;
        loadedTokens = current.value.window;
        if (current.drafted && undrafted?.historyKey === historyKey) {
            draftTokens = Math.max(0, current.value.tokens - undrafted.tokens);
        }
    } else if (measured?.historyKey === historyKey) {
        usedTokens = measured.value.tokens;
        exactFigure = false;
        loadedTokens = measured.value.window;
    } else if (!chat.isGenerating && lastTotal !== null && lastMessage?.role === "assistant") {
        usedTokens = lastTotal;
    }

    const parts = live?.parts ?? measured?.value.parts ?? null;
    const contextBreakdown: ContextBreakdown | null =
        usedTokens === null
            ? null
            : parts
              ? measureBreakdown(parts, usedTokens, 0, ratioFor(model))
              : lastMetrics?.breakdown && usedTokens === lastTotal
                ? lastMetrics.breakdown
                : { messages: usedTokens, system: 0, tools: 0, memory: 0, skills: 0, loadedSkills: 0, summary: 0 };

    const loadedSkillNames = loadedSkillIds(chat.messages, skills).map((id) => ({
        id,
        name: skills.find((skill) => skill.id === id)?.name ?? id,
    }));

    const foldAt = foldWindow(model, modelInfo?.contextLength ?? null, settings.fixedContextSize, loadedTokens ?? 0);
    const contextView = describeContextWindow({
        breakdown: contextBreakdown,
        draftTokens,
        exact: exactFigure,
        windowTokens: foldAt ?? windowCeiling(null, loadedTokens ?? 0),
        windowUnknown: foldAt === null,
        limitTokens: settings.compactLimit ?? null,
        paid: modelInfo?.cloud === true,
        details: contextDetails(parts, loadedSkillNames),
    });

    return {
        filling,
        placePrompt,
        closeFill: () => setFilling(null),
        input,
        setInput,
        attachedFiles,
        reading,
        remarks,
        refusedFiles,
        dismissRefused,
        fileErrors,
        notice,
        micState,
        micDetail,
        micAnalyser,
        slashMatches,
        expandCommands: (text: string) => expandCustomCommand(text, customCommands),
        activeSlashIndex,
        setSlashIndex,
        setCaret,
        chipRanges,
        modelInfo,
        modelProvider,
        thinkingUnavailable,
        toolsUnavailable,
        contextView,
        compacting,
        acceptAttribute,
        speechSupported: isSpeechSupported(),
        handleMicClick,
        runCompact,
        setCompactLimit,
        clearAttachments,
        runSlashCommand,
        addFile,
        removeFile,
        stopReading,
        processFiles,
        pickFiles,
    };
}
