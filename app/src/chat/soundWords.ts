import { useSyncExternalStore } from "react";
import { logRendererError } from "../logger";
import { speechDownloadBytes, transcribeRecording, type HeardRecording } from "../speech";
import type { Attachment } from "../types";
import { soundRefOf } from "./soundRef";

/** The attached recordings whose words are still missing. A finished one is gone from here and has its words in the attachment. */

export type SoundWords =
  | { status: "loading" | "writing"; percent: number }
  /** Speech recognition is not on this computer. It weighs `bytes`, and only a click downloads it. */
  | { status: "ask"; bytes: number }
  /** `download` when speech recognition itself did not arrive. */
  | { status: "failed"; at?: "download" };

interface Job {
  recording: Blob;
  onHeard: (heard: HeardRecording) => void;
  stop: AbortController;
  /** Set by the click that names the size. Another try asks again without it. */
  mayDownload: boolean;
  state: SoundWords;
}

const jobs = new Map<string, Job>();
const listeners = new Set<() => void>();

function show(hash: string, job: Job, state: SoundWords) {
  // One that was removed, or finished, has nothing left to show.
  if (jobs.get(hash) !== job) return;
  job.state = state;
  tell();
}

function tell() {
  for (const listener of listeners) listener();
}

async function write(hash: string, job: Job): Promise<void> {
  const { signal } = (job.stop = new AbortController());
  show(hash, job, { status: "loading", percent: 0 });
  try {
    const bytes = job.mayDownload ? 0 : await speechDownloadBytes();
    if (signal.aborted) return;
    if (bytes > 0) return show(hash, job, { status: "ask", bytes });
    const heard = await transcribeRecording(job.recording, ({ stage, percent }) => show(hash, job, { status: stage, percent }), signal);
    if (signal.aborted || jobs.get(hash) !== job) return;
    jobs.delete(hash);
    job.onHeard(heard);
    tell();
  } catch (error) {
    if (signal.aborted) return;
    logRendererError("chat", "the words of a recording could not be written down", error);
    const download = job.mayDownload && job.state.status === "loading";
    show(hash, job, download ? { status: "failed", at: "download" } : { status: "failed" });
  }
}

/** Follows a recording that was just attached. Its words come by themselves unless something has to be downloaded first. */
export function followSound(hash: string, recording: Blob, onHeard: (heard: HeardRecording) => void): void {
  const running = jobs.get(hash);
  if (running) {
    // The same recording in another chat needs its words only once.
    const { onHeard: tellFirst } = running;
    running.onHeard = (heard) => [tellFirst, onHeard].forEach((tellOne) => tellOne(heard));
    return;
  }
  const job: Job = { recording, onHeard, stop: new AbortController(), mayDownload: false, state: { status: "loading", percent: 0 } };
  jobs.set(hash, job);
  void write(hash, job);
}

/** What the button under a recording does: download speech recognition, or try once more. */
export function writeWords(hash: string): void {
  const job = jobs.get(hash);
  if (!job) return;
  job.mayDownload ||= job.state.status === "ask";
  void write(hash, job);
}

/** Gives up on the words but keeps the recording, which can then be sent without them. */
export function skipWords(hash: string): void {
  const job = jobs.get(hash);
  if (!job) return;
  job.stop.abort();
  show(hash, job, { status: "failed" });
}

export function stopWords(hash: string | undefined): void {
  if (!hash) return;
  jobs.get(hash)?.stop.abort();
  jobs.delete(hash);
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

export const useSoundWords = (hash: string): SoundWords | undefined => useSyncExternalStore(subscribe, () => jobs.get(hash)?.state);

/** How many of these files have words in one of these states. */
const useWordsIn = (files: Attachment[], states: SoundWords["status"][]): number =>
  useSyncExternalStore(
    subscribe,
    () => files.filter((file) => states.some((status) => status === jobs.get(soundRefOf(file)?.hash ?? "")?.state.status)).length,
  );

/** Whether the words of one of these files are being written down right now, so sending waits for them. */
export const useWritingWords = (files: Attachment[]): boolean => useWordsIn(files, ["loading", "writing"]) > 0;

/** How many recordings wait for the person: to download speech recognition, to try again or to go without words. */
export const useWordsToDecide = (files: Attachment[]): number => useWordsIn(files, ["ask", "failed"]);
