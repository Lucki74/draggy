import { useCallback, useEffect, useRef, useState } from "react";
import { logRendererEvent } from "../logger";
import { noteProcessorSupport } from "./nativeVoice";
import type { LocalVoiceDownloadProgress, LocalVoiceStatus } from "../types";
import { backendError } from "../backendErrors";

/** The local voice pack on disk, for Talk's setup card and the row in Settings. It is only ever
 * fetched by `download`, which a person pressed. */

export interface VoicePack {
  /** Null until Rust has answered. */
  status: LocalVoiceStatus | null;
  downloading: boolean;
  /** This screen asked for the download, so leaving it may stop it. */
  requestedHere: boolean;
  progress: LocalVoiceDownloadProgress | null;
  /** Why the last call failed, possibly without words; null while nothing has. */
  error: string | null;
  download: () => void;
  cancel: () => void;
  refresh: () => void;
}

/** How often a download that another screen started is looked at. */
const WATCH_MS = 2000;

const messageOf = (error: unknown) => (error instanceof Error ? error.message : String(error));

async function readStatus(): Promise<{ status?: LocalVoiceStatus; error: string | null }> {
  try {
    return { status: await window.draggy?.voice.status(), error: null };
  } catch (error) {
    logRendererEvent("renderer.voice", "WARN", "voice pack status unavailable", { error });
    return { error: messageOf(error) };
  }
}

export function useVoicePack(active: boolean): VoicePack {
  const [status, setStatus] = useState<LocalVoiceStatus | null>(null);
  const [progress, setProgress] = useState<LocalVoiceDownloadProgress | null>(null);
  const [requested, setRequested] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const read = useCallback(
    () =>
      readStatus().then((answer) => {
        if (!mounted.current) return;
        if (answer.status) {
          noteProcessorSupport(answer.status.supported);
          setStatus(answer.status);
        }
        setError(answer.error);
      }),
    [],
  );

  useEffect(() => {
    if (!active) return;
    void read();
    return window.draggy?.voice.onDownloadProgress((next) => {
      setProgress(next);
      // A download started on another screen has nobody here waiting for its end.
      if (next.filesTotal > 0 && next.filesDone >= next.filesTotal) void read();
    });
  }, [active, read]);

  // Its failure or cancellation is told to that screen only, so this one has to ask.
  const watching = active && !requested && status?.downloading === true && !status.installed;
  useEffect(() => {
    if (!watching) return;
    const timer = setInterval(() => void read(), WATCH_MS);
    return () => clearInterval(timer);
  }, [watching, read]);

  const download = useCallback(() => {
    setRequested(true);
    setError(null);
    setProgress(null);
    const run = async () => {
      let failure: string | null = null;
      try {
        const result = await window.draggy?.voice.download();
        if (!result?.success && !result?.cancelled) failure = result?.error ?? "";
      } catch (thrown) {
        failure = messageOf(thrown);
      }
      if (failure !== null) logRendererEvent("renderer.voice", "WARN", "voice pack download failed", { error: failure });
      if (!mounted.current) return;
      await read();
      setRequested(false);
      setProgress(null);
      if (failure !== null) setError(backendError(failure));
    };
    void run();
  }, [read]);

  const cancel = useCallback(() => {
    window.draggy?.voice
      .cancelDownload()
      .then(read)
      .catch((failure: unknown) => logRendererEvent("renderer.voice", "WARN", "voice pack cancel failed", { error: failure }));
  }, [read]);

  return {
    status,
    requestedHere: requested,
    downloading: requested || (status?.downloading === true && !status.installed),
    progress,
    error,
    download,
    cancel,
    refresh: () => void read(),
  };
}

/** The download as one line: the file underway, without its folder, and how far along it is. */
export function voicePackProgress(pack: VoicePack, t: (key: string) => string): string {
  const file = pack.progress?.file.split(/[\\/]/).pop() ?? "";
  const percent = String(Math.round(pack.progress?.percent ?? 0));
  if (!file) return t("voicePackStarting");
  return t("voicePackDownloading").replace("{file}", file).replace("{percent}", percent);
}
